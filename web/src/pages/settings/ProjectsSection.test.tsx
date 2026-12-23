import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { ApiError } from "../../api";
import { EMPTY_CONFIG, holdReply } from "../../test/fakeServer";
import { deviceView, projectView } from "../../test/fixtures";
import { renderSettings } from "../../test/settingsHarness";
import type { ConfigResponse, DeviceView, ProjectView } from "../../types";

function configWith(projects: ProjectView[], devices: DeviceView[] = []): ConfigResponse {
  return { ...EMPTY_CONFIG, projects, devices };
}

const HOME = deviceView({ name: "demo-home", kind: "server", scope: "personal" });
const LEGACY = deviceView({ name: "demo-legacy", kind: "server", scope: "company" });

function projectsSection() {
  return screen.getByRole("region", { name: "등록한 프로젝트" });
}

const BLOG = projectView();
const API = projectView({
  name: "demo-api",
  scope: "company",
  remote: undefined,
  noRemote: true,
  path: "~/work/demo-api",
  kind: "service",
});

describe("ProjectsSection", () => {
  it("lists registered projects with scope, remote and folder", () => {
    renderSettings(() =>
      configWith([BLOG, API, projectView({ name: "demo-lib", scope: "company", path: undefined })]),
    );
    const section = within(projectsSection());

    const blog = section.getByRole("row", { name: /^demo-blog\b/ });
    expect(within(blog).getByText("개인")).toBeInTheDocument();
    expect(within(blog).getByText("git@example.com:demo/demo-blog.git")).toBeInTheDocument();
    expect(within(blog).getByText("~/code/demo-blog")).toBeInTheDocument();

    const api = section.getByRole("row", { name: /^demo-api\b/ });
    expect(within(api).getByText("회사")).toBeInTheDocument();
    expect(within(api).getByText("(원격 없음)")).toBeInTheDocument();
    expect(within(api).getByText("~/work/demo-api")).toBeInTheDocument();

    const lib = section.getByRole("row", { name: /^demo-lib\b/ });
    expect(within(lib).getByText("이 장비에 폴더 없음")).toBeInTheDocument();
  });

  it("shows the empty state with the way to add a project", () => {
    renderSettings(() => configWith([]));
    const section = within(projectsSection());
    expect(
      section.getByText(
        "등록한 프로젝트가 없습니다. 아래 추천에서 고르거나 새 프로젝트를 더하세요",
      ),
    ).toBeInTheDocument();
    expect(section.getByRole("button", { name: "새 프로젝트" })).toBeInTheDocument();
  });

  it("shows why a project is blocked", () => {
    const reason = "막힘: 원격 주소의 주인(acme)이 개인 계정 목록에 없습니다";
    renderSettings(() =>
      configWith([
        projectView({
          name: "demo-old",
          blocked: "원격 주소의 주인(acme)이 개인 계정 목록에 없습니다",
        }),
      ]),
    );
    expect(within(projectsSection()).getByText(reason)).toBeInTheDocument();
  });

  it("adds a project and shows the server's refusal on the form", async () => {
    const user = userEvent.setup();
    let projects: ProjectView[] = [BLOG];
    let attempts = 0;
    const refusal = "이미 있는 이름입니다: demo-notes";
    const { bodies, writes } = renderSettings(
      () => configWith(projects),
      (method, path) => {
        if (method === "POST" && path === "/api/projects") {
          attempts += 1;
          if (attempts === 1) return { status: 400, body: { error: refusal } };
          projects = [...projects, projectView({ name: "demo-notes", scope: "personal" })];
          return { body: projects[1] };
        }
      },
    );
    const section = within(projectsSection());
    expect(section.queryByLabelText("폴더")).not.toBeInTheDocument();
    await user.click(section.getByRole("button", { name: "새 프로젝트" }));

    // 폴더가 비어 있으면 서버에 보내지 않습니다.
    await user.click(section.getByRole("button", { name: "프로젝트 등록" }));
    expect(section.getByText("폴더를 입력하세요")).toBeInTheDocument();
    expect(section.getByLabelText("폴더")).toHaveFocus();
    expect(writes()).toEqual([]);

    expect(section.getByLabelText("구분")).toHaveValue("company");
    expect(section.getByLabelText("종류")).toHaveValue("");
    expect(section.getByLabelText("이름")).toHaveAttribute(
      "placeholder",
      "비우면 폴더 이름을 씁니다",
    );
    await user.type(section.getByLabelText("폴더"), "~/code/demo-notes");
    await user.selectOptions(section.getByLabelText("구분"), "개인");
    await user.selectOptions(section.getByLabelText("종류"), "내부");
    await user.click(section.getByRole("button", { name: "프로젝트 등록" }));

    // 400의 글이 양식에 보이고, 표와 양식 값은 그대로입니다.
    expect(await section.findByText(refusal)).toHaveClass("text-sev-urgent");
    expect(section.getAllByRole("row")).toHaveLength(2);
    expect(section.getByLabelText("폴더")).toHaveValue("~/code/demo-notes");

    // 다시 보내면 등록되어 표에 나타나고 양식은 닫힙니다.
    await user.click(section.getByRole("button", { name: "프로젝트 등록" }));
    expect(await section.findByRole("row", { name: /^demo-notes\b/ })).toBeInTheDocument();
    expect(section.queryByLabelText("폴더")).not.toBeInTheDocument();
    expect(bodies().map((b) => b.body)).toEqual([
      { path: "~/code/demo-notes", scope: "personal", kind: "internal" },
      { path: "~/code/demo-notes", scope: "personal", kind: "internal" },
    ]);
  });

  it("edits name, scope and kind, and rereads the remote", async () => {
    const user = userEvent.setup();
    let projects: ProjectView[] = [API];
    const { bodies, writes } = renderSettings(
      () => configWith(projects),
      (method, path, body) => {
        if (method === "PUT" && path === "/api/projects/demo-api") {
          const edit = body as { name?: string };
          projects = [{ ...projects[0], ...(edit.name ? { name: edit.name } : {}) }];
          return { body: projects[0] };
        }
      },
    );
    await user.click(screen.getByRole("button", { name: "demo-api 수정" }));
    const dialog = within(await screen.findByRole("dialog"));

    // 처음 값이 들어 있고, 원격은 읽기만 합니다.
    expect(dialog.getByLabelText("이름")).toHaveValue("demo-api");
    expect(dialog.getByLabelText("구분")).toHaveValue("company");
    expect(dialog.getByLabelText("폴더")).toHaveValue("~/work/demo-api");
    expect(dialog.getByLabelText("종류")).toHaveValue("service");
    expect(dialog.getByText("(원격 없음)")).toBeInTheDocument();

    // 바뀐 칸만 보냅니다. 종류를 정하지 않음으로 돌리면 null입니다.
    await user.clear(dialog.getByLabelText("이름"));
    await user.type(dialog.getByLabelText("이름"), "demo-site");
    await user.selectOptions(dialog.getByLabelText("구분"), "개인");
    await user.selectOptions(dialog.getByLabelText("종류"), "정하지 않음");
    await user.click(dialog.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(writes()).toEqual(["PUT /api/projects/demo-api"]);
    expect(bodies()[0].body).toEqual({ name: "demo-site", scope: "personal", kind: null });
    expect(
      await within(projectsSection()).findByRole("row", { name: /^demo-site\b/ }),
    ).toBeInTheDocument();

    // 원격 다시 읽기는 reread만 보내고, 대화상자는 열어 둡니다.
    await user.click(screen.getByRole("button", { name: "demo-site 수정" }));
    const again = within(await screen.findByRole("dialog"));
    await user.click(again.getByRole("button", { name: "원격 다시 읽기" }));
    await waitFor(() => expect(writes()).toHaveLength(2));
    expect(writes()[1]).toBe("PUT /api/projects/demo-site");
    expect(bodies()[1].body).toEqual({ reread: true });
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });

  it("shows the server's refusal in the edit dialog and keeps it open", async () => {
    const user = userEvent.setup();
    const refusal = "이미 점검 중입니다. 끝난 뒤에 다시 해 주세요";
    renderSettings(
      () => configWith([BLOG]),
      (method) => (method === "PUT" ? { status: 409, body: { error: refusal } } : undefined),
    );
    await user.click(screen.getByRole("button", { name: "demo-blog 수정" }));
    const dialog = within(await screen.findByRole("dialog"));
    await user.selectOptions(dialog.getByLabelText("구분"), "회사");
    await user.click(dialog.getByRole("button", { name: "저장" }));
    expect(await dialog.findByText(refusal)).toHaveClass("text-sev-urgent");
    expect(dialog.getByLabelText("구분")).toHaveValue("company");
    expect(within(projectsSection()).getByText("개인")).toBeInTheDocument();
  });

  it("shows each project's base branch and lets it be typed", async () => {
    const user = userEvent.setup();
    let projects: ProjectView[] = [projectView({ base: "release" }), API];
    const { bodies, writes } = renderSettings(
      () => configWith(projects),
      (method, path) => {
        if (method === "POST" && path === "/api/projects") {
          projects = [...projects, projectView({ name: "demo-notes", base: "release" })];
          return { body: projects[2] };
        }
        if (method === "PUT" && path === "/api/projects/demo-blog") {
          projects = [{ ...projects[0], base: undefined }, projects[1]];
          return { body: projects[0] };
        }
      },
    );
    const section = within(projectsSection());

    // 열은 폴더 뒤, 떠 있는 곳 앞입니다. 적지 않았으면 기본 가지입니다.
    const headers = section.getAllByRole("columnheader").map((h) => h.textContent);
    expect(headers.indexOf("기준 가지")).toBe(headers.indexOf("폴더") + 1);
    expect(headers.indexOf("떠 있는 곳")).toBe(headers.indexOf("기준 가지") + 1);
    const blog = section.getByRole("row", { name: /^demo-blog\b/ });
    expect(within(blog).getByText("release")).toBeInTheDocument();
    const api = section.getByRole("row", { name: /^demo-api\b/ });
    expect(within(api).getByText("기본 가지")).toBeInTheDocument();

    // 새 프로젝트 양식에서 적습니다.
    await user.click(section.getByRole("button", { name: "새 프로젝트" }));
    expect(section.getByLabelText("기준 가지")).toHaveAttribute(
      "placeholder",
      "비우면 원격의 기본 가지를 씁니다",
    );
    await user.type(section.getByLabelText("폴더"), "~/code/demo-notes");
    await user.type(section.getByLabelText("기준 가지"), " release ");
    await user.click(section.getByRole("button", { name: "프로젝트 등록" }));
    await waitFor(() => expect(writes()).toEqual(["POST /api/projects"]));
    expect(bodies()[0].body).toEqual({
      path: "~/code/demo-notes",
      scope: "company",
      base: "release",
    });
    expect(await section.findByRole("row", { name: /^demo-notes\b/ })).toBeInTheDocument();

    // 수정 대화상자에는 적어 둔 값이 들어 있고, 비우고 저장하면 지우는 요청(null)이 갑니다.
    await user.click(screen.getByRole("button", { name: "demo-blog 수정" }));
    const dialog = within(await screen.findByRole("dialog"));
    expect(dialog.getByLabelText("기준 가지")).toHaveValue("release");
    expect(dialog.getByLabelText("기준 가지")).toHaveAttribute(
      "placeholder",
      "비우면 원격의 기본 가지를 씁니다",
    );
    await user.clear(dialog.getByLabelText("기준 가지"));
    await user.click(dialog.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(writes()).toEqual(["POST /api/projects", "PUT /api/projects/demo-blog"]);
    expect(bodies()[1].body).toEqual({ base: null });
    expect(
      within(await section.findByRole("row", { name: /^demo-blog\b/ })).getByText("기본 가지"),
    ).toBeInTheDocument();
  });

  it("asks before deleting", async () => {
    const user = userEvent.setup();
    let projects: ProjectView[] = [BLOG, projectView({ name: "a b/c", path: "~/code/abc" })];
    const { writes } = renderSettings(
      () => configWith(projects),
      (method, path) => {
        if (method === "DELETE" && path === "/api/projects/demo-blog") {
          projects = projects.slice(1);
          return { status: 204 };
        }
        if (method === "DELETE") return { status: 204 };
      },
    );
    await user.click(screen.getByRole("button", { name: "demo-blog 삭제" }));
    const dialog = await screen.findByRole("dialog");
    expect(
      within(dialog).getByText(
        "demo-blog 프로젝트를 등록에서 뺍니다. 폴더와 파일은 지우지 않습니다.",
      ),
    ).toBeInTheDocument();
    expect(writes()).toEqual([]);

    // 취소하면 아무것도 보내지 않습니다.
    await user.click(within(dialog).getByRole("button", { name: "취소" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(writes()).toEqual([]);

    await user.click(screen.getByRole("button", { name: "demo-blog 삭제" }));
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "삭제" }),
    );
    await waitFor(() =>
      expect(
        within(projectsSection()).queryByRole("row", { name: /^demo-blog\b/ }),
      ).not.toBeInTheDocument(),
    );
    expect(writes()).toEqual(["DELETE /api/projects/demo-blog"]);
    expect(
      within(projectsSection()).getByRole("heading", { name: "등록한 프로젝트" }),
    ).toHaveFocus();

    // 이름의 공백·슬래시는 주소에 안전하게 넣습니다.
    await user.click(screen.getByRole("button", { name: "a b/c 삭제" }));
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "삭제" }),
    );
    await waitFor(() => expect(writes()).toHaveLength(2));
    expect(writes()[1]).toBe("DELETE /api/projects/a%20b%2Fc");
  });

  it("sends a refused delete to the banner and keeps the row", async () => {
    const user = userEvent.setup();
    const refusal = "이미 점검 중입니다. 끝난 뒤에 다시 해 주세요";
    const { reportError } = renderSettings(
      () => configWith([BLOG]),
      (method) => (method === "DELETE" ? { status: 409, body: { error: refusal } } : undefined),
    );
    await user.click(screen.getByRole("button", { name: "demo-blog 삭제" }));
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "삭제" }),
    );
    await waitFor(() => expect(reportError).toHaveBeenCalledTimes(1));
    expect(reportError.mock.calls[0][0]).toBeInstanceOf(ApiError);
    expect((reportError.mock.calls[0][0] as ApiError).message).toBe(refusal);
    expect(
      within(projectsSection()).getByRole("row", { name: /^demo-blog\b/ }),
    ).toBeInTheDocument();
  });
  it("shows where each project is deployed", () => {
    renderSettings(() =>
      configWith(
        [
          projectView({ name: "demo-box", deployed: "container" }),
          projectView({ name: "demo-site", deployed: "demo-home" }),
          projectView({ name: "demo-none" }),
        ],
        [HOME],
      ),
    );
    const section = within(projectsSection());
    expect(section.getAllByRole("columnheader").map((h) => h.textContent)).toEqual([
      "이름",
      "구분",
      "원격",
      "폴더",
      "기준 가지",
      "떠 있는 곳",
      "수정",
      "삭제",
    ]);
    const cells = (name: RegExp) =>
      within(section.getByRole("row", { name }))
        .getAllByRole("cell")
        .map((c) => c.textContent);
    expect(cells(/^demo-box\b/)[5]).toBe("클라우드 컨테이너");
    expect(cells(/^demo-site\b/)[5]).toBe("demo-home");
    expect(cells(/^demo-none\b/)[5]).toBe("—");
  });

  it("offers none, container and the servers of the chosen scope", async () => {
    const user = userEvent.setup();
    const { bodies } = renderSettings(
      () => configWith([], [HOME, LEGACY, deviceView({ name: "demo-mac", kind: "pc" })]),
      (method, path) =>
        method === "POST" && path === "/api/projects" ? { status: 201, body: BLOG } : undefined,
    );
    const section = within(projectsSection());
    await user.click(section.getByRole("button", { name: "새 프로젝트" }));
    const options = () =>
      within(section.getByLabelText("떠 있는 곳"))
        .getAllByRole("option")
        .map((o) => o.textContent);
    expect(section.getByLabelText("떠 있는 곳")).toHaveValue("");
    expect(options()).toEqual(["없음", "클라우드 컨테이너", "demo-legacy"]);
    expect(section.getByLabelText("떠 있는 곳")).toHaveAccessibleDescription(
      "클라우드 컨테이너는 장비로 등록하지 않은 곳에 떠 있을 때 고릅니다. system-ops는 그곳을 읽지 않습니다. 등록한 서버 안에서 docker로 도는 프로젝트는 그 서버를 고르세요.",
    );
    await user.selectOptions(section.getByLabelText("구분"), "개인");
    expect(options()).toEqual(["없음", "클라우드 컨테이너", "demo-home"]);

    // 고른 서버가 선택지에서 빠지면 없음이 됩니다. 컨테이너는 구분과 상관없이 남습니다.
    await user.selectOptions(section.getByLabelText("구분"), "회사");
    await user.selectOptions(section.getByLabelText("떠 있는 곳"), "demo-legacy");
    expect(section.getByLabelText("떠 있는 곳")).toHaveValue("demo-legacy");
    await user.selectOptions(section.getByLabelText("구분"), "개인");
    expect(section.getByLabelText("떠 있는 곳")).toHaveValue("");
    await user.selectOptions(section.getByLabelText("떠 있는 곳"), "클라우드 컨테이너");
    await user.selectOptions(section.getByLabelText("구분"), "회사");
    expect(section.getByLabelText("떠 있는 곳")).toHaveValue("container");

    await user.selectOptions(section.getByLabelText("떠 있는 곳"), "demo-legacy");
    await user.selectOptions(section.getByLabelText("구분"), "개인");
    await user.type(section.getByLabelText("폴더"), "~/code/demo-notes");
    await user.click(section.getByRole("button", { name: "프로젝트 등록" }));
    await waitFor(() => expect(bodies()).toHaveLength(1));
    expect(bodies()[0].body).toEqual({ path: "~/code/demo-notes", scope: "personal" });
  });

  it("sends the chosen deployed place when adding a project", async () => {
    const user = userEvent.setup();
    const { bodies } = renderSettings(
      () => configWith([], [LEGACY]),
      (method, path) =>
        method === "POST" && path === "/api/projects" ? { status: 201, body: BLOG } : undefined,
    );
    const section = within(projectsSection());
    await user.click(section.getByRole("button", { name: "새 프로젝트" }));
    await user.type(section.getByLabelText("폴더"), "~/code/demo-notes");
    await user.selectOptions(section.getByLabelText("떠 있는 곳"), "demo-legacy");
    await user.click(section.getByRole("button", { name: "프로젝트 등록" }));
    await waitFor(() => expect(bodies()).toHaveLength(1));
    expect(bodies()[0].body).toEqual({
      path: "~/code/demo-notes",
      scope: "company",
      deployed: "demo-legacy",
    });
  });

  it("edits the deployed place and clears it with null", async () => {
    const user = userEvent.setup();
    let projects: ProjectView[] = [projectView({ name: "demo-site", deployed: "demo-home" })];
    const { bodies } = renderSettings(
      () => configWith(projects, [HOME, LEGACY]),
      (method, path) => {
        if (method === "PUT" && path === "/api/projects/demo-site") {
          projects = [{ ...projects[0], deployed: undefined }];
          return { body: projects[0] };
        }
      },
    );
    await user.click(screen.getByRole("button", { name: "demo-site 수정" }));
    const dialog = within(await screen.findByRole("dialog"));
    const select = dialog.getByLabelText("떠 있는 곳");
    expect(select).toHaveValue("demo-home");
    expect(
      within(select)
        .getAllByRole("option")
        .map((o) => o.textContent),
    ).toEqual(["없음", "클라우드 컨테이너", "demo-home"]);
    expect(select).toHaveAccessibleDescription(
      "클라우드 컨테이너는 장비로 등록하지 않은 곳에 떠 있을 때 고릅니다. system-ops는 그곳을 읽지 않습니다. 등록한 서버 안에서 docker로 도는 프로젝트는 그 서버를 고르세요.",
    );

    await user.selectOptions(select, "없음");
    await user.click(dialog.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(bodies()[0].body).toEqual({ deployed: null });
  });

  const LINE = "구분을 바꿔 지운 칸: auto_fix";
  const BLOG_PUT = "/api/projects/demo-blog";
  // 수정 대화상자를 열어 구분을 고치고 저장합니다(BLOG는 개인이라 회사로, 다음 번은 서버의 답에 따라).
  async function saveScope(user: ReturnType<typeof userEvent.setup>, scope: "회사" | "개인") {
    await user.click(screen.getByRole("button", { name: "demo-blog 수정" }));
    const dialog = within(await screen.findByRole("dialog"));
    await user.selectOptions(dialog.getByLabelText("구분"), scope);
    await user.click(dialog.getByRole("button", { name: "저장" }));
  }

  it("shows the cleared-keys line after a scope change", async () => {
    const user = userEvent.setup();
    renderSettings(
      () => configWith([BLOG]),
      (method, path) =>
        method === "PUT" && path === BLOG_PUT
          ? { body: { ...BLOG, scope: "company", clearedLine: LINE } }
          : undefined,
    );
    await saveScope(user, "회사");
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(within(projectsSection()).getByRole("status").textContent).toBe(LINE); // 서버의 글 그대로
  });

  it("keeps the status line empty when the answer has no line", async () => {
    const user = userEvent.setup();
    renderSettings(
      () => configWith([BLOG]),
      (method, path) =>
        method === "PUT" && path === BLOG_PUT ? { body: { ...BLOG, scope: "company" } } : undefined,
    );
    const status = within(projectsSection()).getByRole("status"); // 자리는 처음부터 있다
    expect(status).toBeEmptyDOMElement();
    await saveScope(user, "회사");
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(status).toBeEmptyDOMElement();
  });

  it("clears the line when the next save starts", async () => {
    const user = userEvent.setup();
    let line: string | undefined = LINE;
    const server = holdReply(
      (method, path) =>
        method === "PUT" && path === BLOG_PUT
          ? { body: { ...BLOG, ...(line ? { clearedLine: line } : {}) } }
          : undefined,
      "PUT",
      BLOG_PUT,
    );
    renderSettings(() => configWith([BLOG]), server.handle);
    const status = () => within(projectsSection()).getByRole("status");
    await saveScope(user, "회사");
    await waitFor(() => expect(status().textContent).toBe(LINE));
    // 바뀐 것이 없는 저장은 보내지 않으므로 줄도 그대로다.
    await user.click(screen.getByRole("button", { name: "demo-blog 수정" }));
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "저장" }),
    );
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(status().textContent).toBe(LINE);
    // 다음 저장은 답이 오기 전, 보내기를 시작한 그때 지운다.
    line = undefined;
    server.hold();
    await saveScope(user, "회사");
    await waitFor(() => expect(server.held()).toBe(true));
    expect(status()).toBeEmptyDOMElement();
    server.release();
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    // 원격 다시 읽기도 저장이다: 보낼 때 지우고, 답의 줄을 보이고, 대화상자는 열어 둔다.
    line = LINE;
    await saveScope(user, "회사");
    await waitFor(() => expect(status().textContent).toBe(LINE));
    line = undefined;
    server.hold();
    await user.click(screen.getByRole("button", { name: "demo-blog 수정" }));
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "원격 다시 읽기" }),
    );
    await waitFor(() => expect(server.held()).toBe(true));
    expect(status()).toBeEmptyDOMElement();
    server.release();
    const reread = within(screen.getByRole("dialog")).getByRole("button", {
      name: "원격 다시 읽기",
    });
    await waitFor(() => expect(reread).toBeEnabled()); // 보내는 동안은 막혀 있다
    expect(status()).toBeEmptyDOMElement();
    line = LINE;
    await user.click(reread);
    await waitFor(() => expect(status().textContent).toBe(LINE));
    expect(screen.getByRole("dialog")).toBeInTheDocument();
  });

  it("clears the line when a new project is added or one is deleted", async () => {
    const user = userEvent.setup();
    let projects: ProjectView[] = [BLOG];
    renderSettings(
      () => configWith(projects),
      (method, path) => {
        if (method === "PUT" && path === BLOG_PUT) return { body: { ...BLOG, clearedLine: LINE } };
        if (method === "POST" && path === "/api/projects") {
          projects = [...projects, projectView({ name: "demo-notes", path: "~/code/demo-notes" })];
          return { body: projects[1] };
        }
        if (method === "DELETE" && path === BLOG_PUT) {
          projects = projects.slice(1);
          return { status: 204 };
        }
      },
    );
    const section = within(projectsSection());
    await saveScope(user, "회사");
    await waitFor(() => expect(section.getByRole("status").textContent).toBe(LINE));
    await user.click(section.getByRole("button", { name: "새 프로젝트" }));
    await user.type(section.getByLabelText("폴더"), "~/code/demo-notes");
    await user.click(section.getByRole("button", { name: "프로젝트 등록" }));
    await waitFor(() =>
      expect(section.getByRole("row", { name: /^demo-notes\b/ })).toBeInTheDocument(),
    );
    expect(section.getByRole("status")).toBeEmptyDOMElement();
    await saveScope(user, "회사");
    await waitFor(() => expect(section.getByRole("status").textContent).toBe(LINE));
    // 지우기를 물을 때 취소하면 줄은 남는다.
    await user.click(screen.getByRole("button", { name: "demo-blog 삭제" }));
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "취소" }),
    );
    expect(section.getByRole("status").textContent).toBe(LINE);
    await user.click(screen.getByRole("button", { name: "demo-blog 삭제" }));
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "삭제" }),
    );
    await waitFor(() =>
      expect(section.queryByRole("row", { name: /^demo-blog\b/ })).not.toBeInTheDocument(),
    );
    expect(section.getByRole("status")).toBeEmptyDOMElement();
  });
});
