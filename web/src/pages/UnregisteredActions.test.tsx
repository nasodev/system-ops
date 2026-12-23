// [Q1] 서버 탭의 등록하지 않은 줄에 그리는 등록 칸(단추와 창)의 시험입니다.
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ComponentProps, JSXElementConstructor, ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { holdReply, installFakeServer, type FakeReply } from "../test/fakeServer";
import { deploySection, projectView, unregisteredDeploy } from "../test/fixtures";
import { RegisterGuideContext } from "../state/useRegisterGuide";
import type { ProjectView, UnregisteredDeploy } from "../types";
import { UnregisteredActions } from "./UnregisteredActions";
import { UnregisteredDeploys } from "./UnregisteredDeploys";

// 본보기의 때(2026-12-12T01:00:13Z)에서 3분 뒤입니다.
const NOW = new Date("2026-12-12T01:03:13Z");

// 등록 칸 하나를 그립니다. 서버는 demo-home이고 점검 중이 아닙니다. over로 props를 덮어쓰고, wrapper로 감쌀 수 있습니다.
function renderActions(
  row: UnregisteredDeploy,
  projects: ProjectView[],
  over: Partial<ComponentProps<typeof UnregisteredActions>> = {},
  wrapper?: JSXElementConstructor<{ children: ReactNode }>,
) {
  const refresh = vi.fn(async () => {});
  const reportError = vi.fn();
  const onOtherRepository = vi.fn();
  render(
    <UnregisteredActions
      row={row}
      projects={projects}
      server="demo-home"
      checking={false}
      refresh={refresh}
      reportError={reportError}
      onOtherRepository={onOtherRepository}
      {...over}
    />,
    { wrapper },
  );
  return { refresh, reportError, onOtherRepository };
}

// 바꾸는 요청만 "PUT /api/projects/demo-photos" 꼴로 모읍니다. 읽기(GET)는 뺍니다.
function writes(server: ReturnType<typeof installFakeServer>): string[] {
  return server.calls.filter((c) => !c.startsWith("GET "));
}

// 바꾸는 요청의 본문입니다. 읽기(GET)는 뺍니다.
function bodies(server: ReturnType<typeof installFakeServer>): unknown[] {
  return server.fetchMock.mock.calls
    .filter(([, init]) => (init?.method ?? "GET") !== "GET")
    .map(([, init]) =>
      typeof init?.body === "string" ? (JSON.parse(init.body) as unknown) : undefined,
    );
}

beforeEach(() => {
  sessionStorage.setItem("system-ops-token", "test-token");
});

describe("UnregisteredActions", () => {
  it("says why it links to the registration page", () => {
    const rows: [UnregisteredDeploy, string][] = [
      [
        unregisteredDeploy({ name: "demo-up", repoFromParent: true }),
        "위쪽 폴더의 저장소에서 읽은 것이라 여기서 바로 등록하지 않습니다.",
      ],
      [
        unregisteredDeploy({ name: "demo-none", repo: null, repoHost: null }),
        "저장소를 알 수 없어 여기서 바로 등록하지 않습니다.",
      ],
      [
        unregisteredDeploy({ name: "demo-gitlab", repoHost: "gitlab.example.com" }),
        "저장소의 호스트가 github.com이 아니라 여기서 바로 등록하지 않습니다.",
      ],
      [
        unregisteredDeploy({ name: "demo-dots", repo: "demo/./demo-x" }),
        "저장소 이름이 단순한 꼴이 아니라 여기서 바로 등록하지 않습니다.",
      ],
    ];
    for (const [row, text] of rows) {
      cleanup();
      renderActions(row, []);
      expect(screen.getByText(text)).toBeInTheDocument();
      expect(screen.getByRole("link", { name: "등록 화면으로" })).toHaveAttribute(
        "href",
        "#settings",
      );
    }
    // 같은 저장소로 등록한 프로젝트가 여럿일 때의 글은 그대로이고 까닭 글이 없습니다.
    cleanup();
    renderActions(unregisteredDeploy({ sameRepoAs: ["demo-a", "demo-b"] }), [
      projectView({ name: "demo-a" }),
      projectView({ name: "demo-b" }),
    ]);
    expect(screen.queryByText(/여기서 바로 등록하지 않습니다/)).not.toBeInTheDocument();
  });

  it("moves the deployed place with PUT on the encoded name", async () => {
    const user = userEvent.setup();
    const server = installFakeServer((method) =>
      method === "PUT"
        ? { body: projectView({ name: "demo photos", deployed: "demo-home" }) }
        : undefined,
    );
    renderActions(unregisteredDeploy({ sameRepoAs: ["demo photos"] }), [
      projectView({ name: "demo photos" }),
    ]);
    const button = screen.getByRole("button", {
      name: "demo photos의 떠 있는 곳을 demo-home으로 적기",
    });
    expect(button).toHaveTextContent("떠 있는 곳으로 적기");

    // 떠 있는 곳이 비어 있으면 묻지 않고 바로 보냅니다.
    await user.click(button);
    await waitFor(() => expect(writes(server)).toEqual(["PUT /api/projects/demo%20photos"]));
    expect(bodies(server)).toEqual([{ deployed: "demo-home" }]);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("asks before replacing another deployed place and sends nothing on cancel", async () => {
    const user = userEvent.setup();
    const server = installFakeServer((method) =>
      method === "PUT"
        ? { body: projectView({ name: "demo-photos", deployed: "demo-home" }) }
        : undefined,
    );
    renderActions(unregisteredDeploy({ sameRepoAs: ["demo-photos"] }), [
      projectView({ name: "demo-photos", deployed: "container" }),
    ]);
    const button = screen.getByRole("button", {
      name: "demo-photos의 떠 있는 곳을 demo-home으로 적기",
    });

    await user.click(button);
    const dialog = within(screen.getByRole("dialog", { name: "떠 있는 곳 바꾸기" }));
    expect(
      dialog.getByText(
        'demo-photos의 떠 있는 곳이 지금 "클라우드 컨테이너"입니다. demo-home으로 바꿉니다.',
      ),
    ).toBeInTheDocument();
    await user.click(dialog.getByRole("button", { name: "취소" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(writes(server)).toEqual([]);

    // 바꾸기를 누르면 창을 닫고 보냅니다.
    await user.click(button);
    await user.click(
      within(screen.getByRole("dialog", { name: "떠 있는 곳 바꾸기" })).getByRole("button", {
        name: "바꾸기",
      }),
    );
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    await waitFor(() => expect(writes(server)).toEqual(["PUT /api/projects/demo-photos"]));
    expect(bodies(server)).toEqual([{ deployed: "demo-home" }]);
  });

  it("calls refresh after a move succeeds", async () => {
    const user = userEvent.setup();
    installFakeServer((method) =>
      method === "PUT"
        ? { body: projectView({ name: "demo-photos", deployed: "demo-home" }) }
        : undefined,
    );
    const { refresh, reportError } = renderActions(
      unregisteredDeploy({ sameRepoAs: ["demo-photos"] }),
      [projectView({ name: "demo-photos" })],
    );
    expect(refresh).not.toHaveBeenCalled();

    await user.click(
      screen.getByRole("button", { name: "demo-photos의 떠 있는 곳을 demo-home으로 적기" }),
    );
    await waitFor(() => expect(refresh).toHaveBeenCalledTimes(1));
    expect(reportError).not.toHaveBeenCalled();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("shows the server's refusal under the button and hands 401 up", async () => {
    const user = userEvent.setup();
    // 첫 PUT은 점검 중이라 거절되고, 둘째 PUT은 토큰 문제(401)입니다.
    const replies: FakeReply[] = [
      { status: 409, body: { error: "이미 점검 중입니다" } },
      { status: 401, body: { error: "토큰이 맞지 않습니다" } },
    ];
    installFakeServer((method) => (method === "PUT" ? replies.shift() : undefined));
    const { refresh, reportError } = renderActions(
      unregisteredDeploy({ sameRepoAs: ["demo-photos"] }),
      [projectView({ name: "demo-photos" })],
    );
    const button = screen.getByRole("button", {
      name: "demo-photos의 떠 있는 곳을 demo-home으로 적기",
    });

    await user.click(button);
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("이미 점검 중입니다");
    expect(alert).toHaveClass(
      "mt-1 max-w-[16rem] text-xs break-words whitespace-normal text-sev-urgent",
      { exact: true },
    );
    expect(reportError).not.toHaveBeenCalled();

    // 401은 단추 아래에 적지 않고 위로 넘깁니다.
    await user.click(button);
    await waitFor(() => expect(reportError).toHaveBeenCalledTimes(1));
    expect(reportError).toHaveBeenCalledWith(expect.objectContaining({ status: 401 }));
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(refresh).not.toHaveBeenCalled();
  });

  it("keeps the move button focusable while it sends and sends only once", async () => {
    const user = userEvent.setup();
    const held = holdReply(
      (method) =>
        method === "PUT" ? { status: 409, body: { error: "이미 점검 중입니다" } } : undefined,
      "PUT",
      "/api/projects/demo-photos",
    );
    const server = installFakeServer(held.handle);
    renderActions(unregisteredDeploy({ sameRepoAs: ["demo-photos"] }), [
      projectView({ name: "demo-photos" }),
    ]);
    const button = screen.getByRole("button", {
      name: "demo-photos의 떠 있는 곳을 demo-home으로 적기",
    });

    held.hold();
    await user.click(button);
    await waitFor(() => expect(held.held()).toBe(true));
    // disabled로 막으면 브라우저가 초점을 거둬 body로 떨어지므로 aria-disabled로 막습니다.
    // jsdom은 막힌 단추에서 초점을 거두지 않으므로 초점이 아니라 속성을 봅니다.
    expect(button).toHaveAttribute("aria-disabled", "true");
    expect(button).not.toBeDisabled();
    // 보내는 동안 다시 눌러도 또 보내지 않습니다.
    await user.click(button);
    expect(writes(server)).toEqual(["PUT /api/projects/demo-photos"]);

    await act(async () => held.release());
    expect(await screen.findByRole("alert")).toHaveTextContent("이미 점검 중입니다");
    expect(button).not.toHaveAttribute("aria-disabled", "true");
    expect(writes(server)).toEqual(["PUT /api/projects/demo-photos"]);
  });

  it("disables both buttons while a check runs", () => {
    renderActions(
      unregisteredDeploy({ sameRepoAs: ["demo-photos"] }),
      [projectView({ name: "demo-photos" })],
      { checking: true },
    );
    const mark = screen.getByRole("button", {
      name: "demo-photos의 떠 있는 곳을 demo-home으로 적기",
    });
    expect(mark).toBeDisabled();
    expect(mark).toHaveAttribute("title", "점검이 끝난 뒤에 누르세요");
    // 등록 단추도 꺼집니다.
    renderActions(unregisteredDeploy(), [], { checking: true });
    const register = screen.getByRole("button", { name: "demo-shop 등록" });
    expect(register).toBeDisabled();
    expect(register).toHaveAttribute("title", "점검이 끝난 뒤에 누르세요");
  });

  it("shows no button on an unsorted bundle or a repository registered twice", () => {
    // 가르지 못한 묶음은 같은 저장소의 프로젝트가 하나여도 단추가 없습니다.
    renderActions(
      unregisteredDeploy({ name: "demo-cache", unread: "timeout", sameRepoAs: ["demo-photos"] }),
      [projectView({ name: "demo-photos" })],
    );
    // 같은 저장소의 프로젝트가 둘이면 어느 하나를 고르지 않습니다.
    renderActions(unregisteredDeploy({ sameRepoAs: ["demo-a", "demo-b"] }), [
      projectView({ name: "demo-a" }),
      projectView({ name: "demo-b" }),
    ]);
    expect(screen.getByText("—")).toBeInTheDocument();
    expect(
      screen.getByText(
        "같은 저장소로 등록한 프로젝트가 여럿입니다: demo-a, demo-b. 등록 화면의 프로젝트 수정에서 떠 있는 곳을 적으세요.",
      ),
    ).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "등록 화면으로" })).toHaveAttribute(
      "href",
      "#settings",
    );
    expect(screen.queryByText("떠 있는 곳으로 적기")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /등록$/ })).not.toBeInTheDocument();
  });

  it("links to the registration page for a parent folder repository without a project", () => {
    // sameRepoAs의 이름이 설정에 없으면 같은 저장소의 프로젝트가 없는 것입니다.
    renderActions(
      unregisteredDeploy({
        repoFromParent: true,
        repoHost: "github.com",
        sameRepoAs: ["demo-gone"],
      }),
      [projectView({ name: "demo-photos" })],
    );
    expect(screen.getByRole("link", { name: "등록 화면으로" })).toHaveAttribute(
      "href",
      "#settings",
    );
    expect(screen.queryByText("떠 있는 곳으로 적기")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /등록$/ })).not.toBeInTheDocument();
  });

  it("shows no register button for other hosts or dot segments", () => {
    const rows = [
      unregisteredDeploy({ name: "demo-gitlab", repoHost: "gitlab.example.com" }),
      unregisteredDeploy({ name: "demo-alias", repoHost: "demo-alias" }),
      unregisteredDeploy({ name: "demo-nohost", repoHost: null }),
      unregisteredDeploy({ name: "demo-up", repo: "demo/.." }),
      unregisteredDeploy({ name: "demo-here", repo: "demo/./demo-x" }),
      // 같은 자료에 github.com의 보통 저장소 하나를 함께 넣어, 그 줄에만 단추가 있음을 봅니다.
      unregisteredDeploy(),
    ];
    for (const row of rows) renderActions(row, []);
    expect(screen.getAllByRole("button").map((b) => b.getAttribute("aria-label"))).toEqual([
      "demo-shop 등록",
    ]);
    const links = screen.getAllByRole("link", { name: "등록 화면으로" });
    expect(links).toHaveLength(5);
    for (const link of links) expect(link).toHaveAttribute("href", "#settings");
  });

  it("registers without a folder by sending the server's address", async () => {
    const user = userEvent.setup();
    const server = installFakeServer((method, path) =>
      method === "POST" && path === "/api/projects"
        ? {
            body: projectView({
              name: "demo-shop",
              remote: "https://github.com/demo/demo-shop.git",
              path: undefined,
              deployed: "demo-home",
            }),
          }
        : undefined,
    );
    const { refresh, reportError, onOtherRepository } = renderActions(unregisteredDeploy(), []);

    await user.click(screen.getByRole("button", { name: "demo-shop 등록" }));
    const dialog = within(screen.getByRole("dialog", { name: "프로젝트 등록" }));
    await user.click(dialog.getByRole("button", { name: "프로젝트 등록" }));
    await waitFor(() => expect(refresh).toHaveBeenCalledTimes(1));
    expect(writes(server)).toEqual(["POST /api/projects"]);
    expect(bodies(server)).toEqual([
      {
        remote: "https://github.com/demo/demo-shop.git",
        name: "demo-shop",
        scope: "personal",
        deployed: "demo-home",
      },
    ]);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(reportError).not.toHaveBeenCalled();
    expect(onOtherRepository).not.toHaveBeenCalled();
  });

  it("never warns about another repository when registering without a folder", async () => {
    const user = userEvent.setup();
    // 답의 원격이 후보와 다른 저장소인 것과, 답에 원격이 없는 것입니다.
    for (const remote of ["https://github.com/demo/other.git", undefined]) {
      installFakeServer((method, path) =>
        method === "POST" && path === "/api/projects"
          ? {
              body: projectView({
                name: "demo-shop",
                remote,
                path: undefined,
                deployed: "demo-home",
              }),
            }
          : undefined,
      );
      const { refresh, onOtherRepository } = renderActions(unregisteredDeploy(), []);

      await user.click(screen.getByRole("button", { name: "demo-shop 등록" }));
      const dialog = within(screen.getByRole("dialog", { name: "프로젝트 등록" }));
      await user.click(dialog.getByRole("button", { name: "프로젝트 등록" }));
      await waitFor(() => expect(refresh).toHaveBeenCalledTimes(1));
      expect(onOtherRepository).not.toHaveBeenCalled();
      cleanup();
    }
  });

  it("keeps the window open with the server's refusal", async () => {
    const user = userEvent.setup();
    const refusal = "원격 주소의 주인(demo)이 개인 계정 목록에 없습니다";
    const server = installFakeServer((method) =>
      method === "POST" ? { status: 400, body: { error: refusal } } : undefined,
    );
    const { refresh } = renderActions(unregisteredDeploy(), []);

    await user.click(screen.getByRole("button", { name: "demo-shop 등록" }));
    const dialog = within(screen.getByRole("dialog", { name: "프로젝트 등록" }));
    const name = dialog.getByRole("textbox", { name: "이름" });
    await user.clear(name);
    await user.type(name, "demo-shop-2");
    await user.type(dialog.getByRole("textbox", { name: "폴더 (선택)" }), "~/dev/demo-shop");
    await user.click(dialog.getByRole("button", { name: "프로젝트 등록" }));

    const alert = await dialog.findByRole("alert");
    expect(alert).toHaveTextContent(refusal);
    expect(alert).toHaveClass("text-sev-urgent");
    expect(screen.getByRole("dialog", { name: "프로젝트 등록" })).toBeInTheDocument();
    expect(dialog.getByRole("textbox", { name: "이름" })).toHaveValue("demo-shop-2");
    expect(dialog.getByRole("textbox", { name: "폴더 (선택)" })).toHaveValue("~/dev/demo-shop");
    expect(writes(server)).toEqual(["POST /api/projects"]);
    expect(refresh).not.toHaveBeenCalled();
  });

  it("keeps the register window open on Escape while it sends", async () => {
    const user = userEvent.setup();
    const refusal = "원격 주소의 주인(demo)이 개인 계정 목록에 없습니다";
    const held = holdReply(
      (method) => (method === "POST" ? { status: 400, body: { error: refusal } } : undefined),
      "POST",
      "/api/projects",
    );
    installFakeServer(held.handle);
    renderActions(unregisteredDeploy(), []);

    await user.click(screen.getByRole("button", { name: "demo-shop 등록" }));
    const dialog = within(screen.getByRole("dialog", { name: "프로젝트 등록" }));
    held.hold();
    await user.click(dialog.getByRole("button", { name: "프로젝트 등록" }));
    await waitFor(() => expect(held.held()).toBe(true));
    // 보내는 동안에는 Esc로 창을 닫지 않습니다. 꺼진 단추는 키를 받지 않으므로 창 안의 이름 칸에서 누릅니다.
    await user.click(dialog.getByRole("textbox", { name: "이름" }));
    await user.keyboard("{Escape}");
    expect(screen.getByRole("dialog", { name: "프로젝트 등록" })).toBeInTheDocument();
    expect(dialog.getByRole("button", { name: "프로젝트 등록" })).toBeDisabled();

    await act(async () => held.release());
    expect(await dialog.findByRole("alert")).toHaveTextContent(refusal);
    expect(screen.getByRole("dialog", { name: "프로젝트 등록" })).toBeInTheDocument();
  });

  it("warns when the registered folder is another repository", async () => {
    const user = userEvent.setup();
    const server = installFakeServer((method, path) =>
      method === "POST" && path === "/api/projects"
        ? {
            body: projectView({
              name: "demo-shop",
              remote: "https://github.com/demo/other.git",
              path: "~/dev/demo-shop",
              deployed: "demo-home",
            }),
          }
        : undefined,
    );
    // 둘째 묶음을 그려야 표 위의 줄이 보입니다. 설정은 바뀌지 않으므로 후보 줄이 남습니다.
    render(
      <UnregisteredDeploys
        deploy={deploySection({ unsorted: 0, unregistered: [unregisteredDeploy()] })}
        readAt="2026-12-12T01:00:13Z"
        server="demo-home"
        projects={[]}
        fresh
        now={NOW}
        checking={false}
        refresh={vi.fn(async () => {})}
        reportError={vi.fn()}
      />,
    );

    await user.click(screen.getByRole("button", { name: "demo-shop 등록" }));
    const dialog = within(screen.getByRole("dialog", { name: "프로젝트 등록" }));
    await user.type(dialog.getByRole("textbox", { name: "폴더 (선택)" }), "~/dev/demo-shop");
    await user.click(dialog.getByRole("button", { name: "프로젝트 등록" }));

    const group = within(screen.getByRole("region", { name: "등록하지 않은 것" }));
    const line = await group.findByText(
      "방금 등록한 폴더는 demo-shop과 다른 저장소입니다. 등록 화면에서 그 프로젝트의 폴더를 고치거나 지우세요.",
    );
    expect(bodies(server)).toEqual([
      { path: "~/dev/demo-shop", name: "demo-shop", scope: "personal", deployed: "demo-home" },
    ]);
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    const table = group.getByRole("table");
    expect(within(table).getByRole("row", { name: /^demo-shop\b/ })).toBeInTheDocument();
    expect(line.compareDocumentPosition(table) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("opens the register window filled from the server row", async () => {
    const user = userEvent.setup();
    const server = installFakeServer();
    // 첫 줄의 이름은 후보의 이름이고, 이름 칸의 처음 값은 저장소 이름입니다.
    renderActions(unregisteredDeploy({ name: "demo-shop-stack", repo: "demo/demo-shop" }), []);

    await user.click(screen.getByRole("button", { name: "demo-shop-stack 등록" }));
    const dialog = within(screen.getByRole("dialog", { name: "프로젝트 등록" }));
    expect(
      dialog.getByText("demo-home에 떠 있는 demo-shop-stack을 개인 프로젝트로 등록합니다."),
    ).toBeInTheDocument();
    expect(dialog.getByText("등록할 원격 주소")).toBeInTheDocument();
    expect(dialog.getByText("https://github.com/demo/demo-shop.git")).toBeInTheDocument();
    expect(dialog.getByText("서버에서 읽은 값으로 채웠습니다")).toBeInTheDocument();
    expect(dialog.getByText("구분")).toBeInTheDocument();
    expect(dialog.getByText("개인")).toBeInTheDocument();
    expect(dialog.getByText("떠 있는 곳")).toBeInTheDocument();
    expect(dialog.getByText("demo-home")).toBeInTheDocument();
    expect(dialog.getByRole("textbox", { name: "이름" })).toHaveValue("demo-shop");
    expect(dialog.getByRole("textbox", { name: "폴더 (선택)" })).toHaveValue("");
    expect(
      dialog.getByText(
        "system-ops를 켠 장비에 받아 둔 폴더가 있으면 적으세요. 폴더가 있어야 반영된 커밋을 기준 가지와 견줍니다. 비우면 폴더 없이 등록합니다.",
      ),
    ).toBeInTheDocument();
    expect(
      dialog.getByText("개인 계정 목록과 그 밖의 값은 등록 화면에서 고칩니다."),
    ).toBeInTheDocument();
    expect(dialog.getByRole("button", { name: "취소" })).toBeInTheDocument();
    expect(dialog.queryByRole("button", { name: "폴더 고르기" })).not.toBeInTheDocument();

    // 이름을 비우면 보내지 않고 이름 칸으로 초점을 옮깁니다.
    await user.clear(dialog.getByRole("textbox", { name: "이름" }));
    await user.click(dialog.getByRole("button", { name: "프로젝트 등록" }));
    expect(dialog.getByText("이름을 입력하세요")).toBeInTheDocument();
    expect(dialog.getByRole("textbox", { name: "이름" })).toHaveFocus();
    expect(writes(server)).toEqual([]);
  });

  it("hands the server name to the guide from both register links", async () => {
    const user = userEvent.setup();
    const spy = vi.fn();
    const wrapper = ({ children }: { children: ReactNode }) => (
      <RegisterGuideContext value={spy}>{children}</RegisterGuideContext>
    );

    // 까닭 줄의 링크입니다.
    renderActions(unregisteredDeploy({ repoHost: "gitlab.example.com" }), [], {}, wrapper);
    await user.click(screen.getByRole("link", { name: "등록 화면으로" }));
    expect(spy).toHaveBeenCalledTimes(1);
    expect(spy).toHaveBeenLastCalledWith("demo-home");

    // 같은 저장소로 등록한 프로젝트가 여럿인 줄의 링크입니다.
    cleanup();
    renderActions(
      unregisteredDeploy({ sameRepoAs: ["demo-a", "demo-b"] }),
      [projectView({ name: "demo-a" }), projectView({ name: "demo-b" })],
      {},
      wrapper,
    );
    await user.click(screen.getByRole("link", { name: "등록 화면으로" }));
    expect(spy).toHaveBeenCalledTimes(2);
    expect(spy).toHaveBeenLastCalledWith("demo-home");
    expect(spy.mock.calls).toEqual([["demo-home"], ["demo-home"]]);
  });
});
