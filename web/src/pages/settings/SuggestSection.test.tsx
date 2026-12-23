import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { EMPTY_CONFIG, holdReply, type FakeHandler } from "../../test/fakeServer";
import { candidate } from "../../test/fixtures";
import { renderSettings } from "../../test/settingsHarness";
import type { CandidateView, ConfigResponse, SuggestionsResponse } from "../../types";

const NOTES = candidate();
const TOOL = candidate({
  name: "demo-tool",
  path: "~/code/demo-tool",
  remote: null,
  stack: ["Python"],
  guessedScope: "company",
});
const LIB = candidate({
  name: "demo-lib",
  path: "~/code/demo-lib",
  remote: "git@example.com:acme/demo-lib.git",
  stack: ["Rust"],
  guessedScope: "company",
});

function suggestSection() {
  return screen.getByRole("region", { name: "추천" });
}

// 추천을 서버가 지금 가진 목록으로 답하는 틀입니다. 시험이 list를 바꾸면 다음 읽기에 반영됩니다.
function suggestions(
  state: { candidates: CandidateView[]; missingRoots?: string[] },
  more: FakeHandler = () => undefined,
): FakeHandler {
  return (method, path, body) => {
    const custom = more(method, path, body);
    if (custom) return custom;
    if (method === "GET" && path === "/api/suggestions") {
      const answer: SuggestionsResponse = {
        candidates: state.candidates,
        missingRoots: state.missingRoots ?? [],
      };
      return { body: answer };
    }
  };
}

const config =
  (overrides: Partial<ConfigResponse> = {}) =>
  () => ({
    ...EMPTY_CONFIG,
    ...overrides,
  });

describe("SuggestSection", () => {
  it("lists candidates with a guessed scope the user can change", async () => {
    const user = userEvent.setup();
    renderSettings(config(), suggestions({ candidates: [NOTES, TOOL] }));
    const section = within(suggestSection());

    const notes = await section.findByRole("row", { name: /demo-notes/ });
    expect(within(notes).getByLabelText("demo-notes 구분")).toHaveValue("personal");
    expect(within(notes).getByText("git@example.com:demo/demo-notes.git")).toBeInTheDocument();
    expect(within(notes).getByText("Next.js")).toBeInTheDocument();
    expect(within(notes).getByRole("checkbox")).not.toBeChecked();

    const tool = section.getByRole("row", { name: /demo-tool/ });
    expect(within(tool).getByLabelText("demo-tool 구분")).toHaveValue("company");
    expect(within(tool).getByText("(원격 없음)")).toBeInTheDocument();
    expect(within(tool).getByText("Python")).toBeInTheDocument();

    await user.selectOptions(within(tool).getByLabelText("demo-tool 구분"), "개인");
    expect(within(tool).getByLabelText("demo-tool 구분")).toHaveValue("personal");
  });

  // 이름이 같은 후보 둘도 폴더로 가려 볼 수 있습니다.
  it("shows each candidate's folder under its name", async () => {
    const copy = candidate({ path: "~/work/demo-notes" });
    renderSettings(config(), suggestions({ candidates: [NOTES, copy] }));
    const section = within(suggestSection());
    const rows = await section.findAllByRole("row", { name: /demo-notes/ });
    expect(rows).toHaveLength(2);
    expect(within(rows[0]).getByText("~/code/demo-notes")).toBeInTheDocument();
    expect(within(rows[1]).getByText("~/work/demo-notes")).toBeInTheDocument();
  });

  it("says when there is nothing to suggest", async () => {
    renderSettings(config(), suggestions({ candidates: [] }));
    expect(
      await within(suggestSection()).findByText("추천할 것이 없습니다. 훑을 폴더를 더해 보세요"),
    ).toBeInTheDocument();
  });

  it("registers the checked candidates one request each and keeps the failed ones with their reason", async () => {
    const user = userEvent.setup();
    const state = { candidates: [NOTES, TOOL, LIB] };
    const reason =
      "구분을 개인으로 할 수 없습니다: 원격 주소의 주인(acme)이 개인 계정 목록에 없습니다";
    const { bodies, writes } = renderSettings(
      config(),
      suggestions(state, (method, path, body) => {
        if (method === "POST" && path === "/api/projects") {
          const { path: folder } = body as { path: string };
          if (folder === TOOL.path) return { status: 400, body: { error: reason } };
          state.candidates = state.candidates.filter((c) => c.path !== folder);
          return { body: { name: "x", scope: "personal", noRemote: false } };
        }
      }),
    );
    const section = within(suggestSection());
    await section.findByRole("row", { name: /demo-notes/ });
    // 셋 다 고르고, 셋째의 구분은 개인으로 바꿉니다.
    for (const name of ["demo-notes", "demo-tool", "demo-lib"]) {
      await user.click(section.getByRole("checkbox", { name: `${name} 고르기` }));
    }
    await user.selectOptions(section.getByLabelText("demo-lib 구분"), "개인");
    await user.click(section.getByRole("button", { name: "고른 것 등록" }));

    // 줄 순서대로 하나씩 보내고, 둘째가 거절돼도 셋째까지 갑니다.
    await waitFor(() => expect(writes()).toHaveLength(3));
    expect(writes()).toEqual(["POST /api/projects", "POST /api/projects", "POST /api/projects"]);
    expect(bodies().map((b) => b.body)).toEqual([
      { path: "~/code/demo-notes", scope: "personal" },
      { path: "~/code/demo-tool", scope: "company" },
      { path: "~/code/demo-lib", scope: "personal" },
    ]);

    // 등록된 것은 목록에서 빠지고, 거절된 줄에는 까닭이 보이며 그대로 고른 채입니다.
    await waitFor(() =>
      expect(section.queryByRole("row", { name: /demo-notes/ })).not.toBeInTheDocument(),
    );
    expect(section.queryByRole("row", { name: /demo-lib/ })).not.toBeInTheDocument();
    const tool = section.getByRole("row", { name: /demo-tool/ });
    expect(within(tool).getByText(reason)).toBeInTheDocument();
    expect(within(tool).getByRole("checkbox")).toBeChecked();
  });

  it("a candidate that cannot be registered has no checkbox and says why", async () => {
    const reason = "이미 등록한 폴더입니다: demo-blog";
    renderSettings(
      config(),
      suggestions({
        candidates: [
          candidate({ name: "demo-blog", path: "~/copy/demo-blog", cannotRegister: reason }),
        ],
      }),
    );
    const row = await within(suggestSection()).findByRole("row", { name: /demo-blog/ });
    expect(within(row).queryByRole("checkbox")).not.toBeInTheDocument();
    expect(within(row).getByText(reason)).toBeInTheDocument();
  });

  it("names the registered project of the same repository and keeps the checkbox", async () => {
    renderSettings(
      config(),
      suggestions({ candidates: [candidate({ name: "admin", sameRepoAs: "demo-blog" })] }),
    );
    const row = await within(suggestSection()).findByRole("row", { name: /admin/ });
    expect(
      within(row).getByText("같은 저장소가 이미 등록돼 있습니다: demo-blog"),
    ).toBeInTheDocument();
    expect(within(row).getByRole("checkbox")).toBeEnabled();
  });

  it("a candidate with several remotes asks which one before it can be checked", async () => {
    const user = userEvent.setup();
    const two = candidate({
      name: "demo-two",
      path: "~/code/demo-two",
      remote: null,
      remoteChoices: [
        { name: "upstream", url: "git@example.com:demo/two.git" },
        { name: "fork", url: "git@example.com:demo/two-fork.git" },
      ],
    });
    const { bodies } = renderSettings(
      config(),
      suggestions({ candidates: [two] }, (m, p) => {
        if (m === "POST" && p === "/api/projects") return { body: {} };
      }),
    );
    const section = within(suggestSection());
    const row = within(await section.findByRole("row", { name: /demo-two/ }));
    const checkbox = row.getByRole("checkbox");
    const choose = row.getByLabelText("demo-two 원격 고르기");
    expect(checkbox).toBeDisabled();
    expect(
      within(choose)
        .getAllByRole("option")
        .map((o) => o.textContent),
    ).toEqual(["원격을 고르세요", "upstream", "fork"]);

    await user.selectOptions(choose, "fork");
    expect(checkbox).toBeEnabled();
    await user.click(checkbox);
    await user.click(section.getByRole("button", { name: "고른 것 등록" }));
    await waitFor(() => expect(bodies()).toHaveLength(1));
    expect(bodies()[0].body).toEqual({
      path: "~/code/demo-two",
      scope: "personal",
      remoteName: "fork",
    });
  });

  it("hides a candidate and shows it again from the hidden list", async () => {
    const user = userEvent.setup();
    const state = { candidates: [NOTES, TOOL] };
    const { writes } = renderSettings(
      config(),
      suggestions(state, (method, path, body) => {
        if (method === "POST" && path === "/api/suggest/hidden") {
          const folder = (body as { path: string }).path;
          state.candidates = state.candidates.map((c) =>
            c.path === folder ? { ...c, hidden: true } : c,
          );
          return { status: 204 };
        }
        if (method === "DELETE" && path.startsWith("/api/suggest/hidden?")) {
          state.candidates = state.candidates.map((c) => ({ ...c, hidden: false }));
          return { status: 204 };
        }
      }),
    );
    const section = within(suggestSection());
    await section.findByRole("row", { name: /demo-notes/ });
    expect(section.queryByRole("button", { name: /숨긴 것/ })).not.toBeInTheDocument();

    await user.click(section.getByRole("button", { name: "demo-notes 숨기기" }));
    await waitFor(() =>
      expect(section.queryByRole("row", { name: /demo-notes/ })).not.toBeInTheDocument(),
    );
    expect(writes()).toEqual(["POST /api/suggest/hidden"]);

    const toggle = section.getByRole("button", { name: "숨긴 것 보기 (1)" });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    await user.click(toggle);
    // 켜면 이름이 바뀌고 펼친 단추(aria-expanded)가 됩니다.
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(toggle).toHaveAccessibleName("숨긴 것 감추기");
    const hidden = within(section.getByRole("list", { name: "숨긴 추천" }));
    expect(hidden.getByText("demo-notes")).toBeInTheDocument();
    await user.click(hidden.getByRole("button", { name: "demo-notes 다시 보이기" }));
    expect(await section.findByRole("row", { name: /demo-notes/ })).toBeInTheDocument();
    expect(writes()[1]).toBe(`DELETE /api/suggest/hidden?path=${encodeURIComponent(NOTES.path)}`);
    expect(section.queryByRole("button", { name: /숨긴 것/ })).not.toBeInTheDocument();
  });

  it("숨긴 것이 모두 돌아오면 보기가 꺼져, 다음에 숨겨도 숨긴 목록이 저절로 열리지 않는다", async () => {
    const user = userEvent.setup();
    const state = { candidates: [{ ...NOTES, hidden: true }, TOOL] };
    renderSettings(
      config(),
      suggestions(state, (method, path, body) => {
        if (method === "POST" && path === "/api/suggest/hidden") {
          const folder = (body as { path: string }).path;
          state.candidates = state.candidates.map((c) =>
            c.path === folder ? { ...c, hidden: true } : c,
          );
          return { status: 204 };
        }
        if (method === "DELETE" && path.startsWith("/api/suggest/hidden?")) {
          state.candidates = state.candidates.map((c) => ({ ...c, hidden: false }));
          return { status: 204 };
        }
      }),
    );
    const section = within(suggestSection());
    await user.click(await section.findByRole("button", { name: "숨긴 것 보기 (1)" }));
    await user.click(section.getByRole("button", { name: "demo-notes 다시 보이기" }));
    await section.findByRole("row", { name: /demo-notes/ });
    expect(section.queryByRole("button", { name: /숨긴 것/ })).not.toBeInTheDocument();

    await user.click(section.getByRole("button", { name: `${TOOL.name} 숨기기` }));
    const toggle = await section.findByRole("button", { name: "숨긴 것 보기 (1)" });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(section.queryByRole("list", { name: "숨긴 추천" })).not.toBeInTheDocument();
  });

  it("숨긴 것이 남아 있으면 하나를 다시 보여도 숨긴 목록은 열린 채이고 단추의 수가 준다", async () => {
    const user = userEvent.setup();
    const state = {
      candidates: [{ ...NOTES, hidden: true }, { ...TOOL, hidden: true }, LIB],
    };
    renderSettings(
      config(),
      suggestions(state, (method, path) => {
        if (method === "DELETE" && path.startsWith("/api/suggest/hidden?")) {
          const folder = new URLSearchParams(path.split("?")[1]).get("path");
          state.candidates = state.candidates.map((c) =>
            c.path === folder ? { ...c, hidden: false } : c,
          );
          return { status: 204 };
        }
      }),
    );
    const section = within(suggestSection());
    await user.click(await section.findByRole("button", { name: "숨긴 것 보기 (2)" }));
    await user.click(section.getByRole("button", { name: "demo-notes 다시 보이기" }));
    await section.findByRole("row", { name: /demo-notes/ });

    // demo-tool은 아직 숨긴 채라 숨긴 목록은 열려 있고, 그 안에 demo-tool만 남습니다.
    const toggle = section.getByRole("button", { name: "숨긴 것 감추기" });
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    const hidden = within(section.getByRole("list", { name: "숨긴 추천" }));
    expect(hidden.getByText("demo-tool")).toBeInTheDocument();
    expect(hidden.queryByText("demo-notes")).not.toBeInTheDocument();

    await user.click(toggle);
    expect(section.getByRole("button", { name: "숨긴 것 보기 (1)" })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
  });

  it("숨기기·다시 보이기·폴더 빼기가 끝나면 초점이 추천 제목으로 간다", async () => {
    const user = userEvent.setup();
    const state = { candidates: [NOTES, TOOL] };
    let roots = ["~/code"];
    renderSettings(
      () => ({ ...EMPTY_CONFIG, roots }),
      suggestions(state, (method, path, body) => {
        if (method === "POST" && path === "/api/suggest/hidden") {
          const folder = (body as { path: string }).path;
          state.candidates = state.candidates.map((c) =>
            c.path === folder ? { ...c, hidden: true } : c,
          );
          return { status: 204 };
        }
        if (method === "DELETE" && path.startsWith("/api/suggest/hidden?")) {
          state.candidates = state.candidates.map((c) => ({ ...c, hidden: false }));
          return { status: 204 };
        }
        if (method === "DELETE" && path.startsWith("/api/suggest/roots?")) {
          roots = [];
          return { status: 204 };
        }
      }),
    );
    const section = within(suggestSection());
    const heading = section.getByRole("heading", { name: "추천" });
    await section.findByRole("row", { name: /demo-notes/ });

    // 누른 단추가 줄과 함께 사라져도 초점이 body로 떨어지지 않습니다.
    await user.click(section.getByRole("button", { name: "demo-notes 숨기기" }));
    await waitFor(() =>
      expect(section.queryByRole("row", { name: /demo-notes/ })).not.toBeInTheDocument(),
    );
    await waitFor(() => expect(heading).toHaveFocus());

    await user.click(section.getByRole("button", { name: "숨긴 것 보기 (1)" }));
    await user.click(section.getByRole("button", { name: "demo-notes 다시 보이기" }));
    await section.findByRole("row", { name: /demo-notes/ });
    await waitFor(() => expect(heading).toHaveFocus());

    await user.click(section.getByRole("button", { name: "훑는 폴더 빼기: ~/code" }));
    await waitFor(() => expect(section.queryByText("~/code")).not.toBeInTheDocument());
    await waitFor(() => expect(heading).toHaveFocus());
  });

  it("다시 불러오는 동안 다른 칸으로 옮긴 초점은 다시 불러온 뒤에도 그 칸에 남는다", async () => {
    const user = userEvent.setup();
    const state = { candidates: [NOTES, TOOL] };
    const server = holdReply(
      suggestions(state, (method, path, body) => {
        if (method === "POST" && path === "/api/suggest/hidden") {
          const folder = (body as { path: string }).path;
          state.candidates = state.candidates.map((c) =>
            c.path === folder ? { ...c, hidden: true } : c,
          );
          return { status: 204 };
        }
      }),
      "GET",
      "/api/suggestions",
    );
    renderSettings(config(), server.handle);
    const section = within(suggestSection());
    const heading = section.getByRole("heading", { name: "추천" });
    await section.findByRole("row", { name: /demo-notes/ });

    // 숨기기 뒤의 다시 읽기를 붙잡아 둡니다. (훑는 폴더가 큰 장비)
    server.hold();
    await user.click(section.getByRole("button", { name: "demo-notes 숨기기" }));
    await waitFor(() => expect(server.held()).toBe(true));

    // 그동안 등록한 프로젝트의 새 프로젝트 양식을 열어 폴더를 적기 시작합니다.
    const projects = within(screen.getByRole("region", { name: "등록한 프로젝트" }));
    await user.click(projects.getByRole("button", { name: "새 프로젝트" }));
    const folder = projects.getByLabelText("폴더");
    await user.click(folder);
    await user.keyboard("~/code/de");

    await act(async () => server.release());
    await waitFor(() =>
      expect(section.queryByRole("row", { name: /demo-notes/ })).not.toBeInTheDocument(),
    );
    await user.keyboard("mo-notes");
    expect(folder).toHaveFocus();
    expect(folder).toHaveValue("~/code/demo-notes");
    expect(heading).not.toHaveFocus();
  });

  it("고른 후보를 숨겼다 다시 보이면 고른 표시·구분·원격 없이 돌아온다", async () => {
    const user = userEvent.setup();
    const two = candidate({
      name: "demo-two",
      path: "~/code/demo-two",
      remote: null,
      remoteChoices: [
        { name: "upstream", url: "git@example.com:demo/two.git" },
        { name: "fork", url: "git@example.com:demo/two-fork.git" },
      ],
    });
    const state = { candidates: [two, NOTES] };
    renderSettings(
      config(),
      suggestions(state, (method, path, body) => {
        if (method === "POST" && path === "/api/suggest/hidden") {
          const folder = (body as { path: string }).path;
          state.candidates = state.candidates.map((c) =>
            c.path === folder ? { ...c, hidden: true } : c,
          );
          return { status: 204 };
        }
        if (method === "DELETE" && path.startsWith("/api/suggest/hidden?")) {
          state.candidates = state.candidates.map((c) => ({ ...c, hidden: false }));
          return { status: 204 };
        }
      }),
    );
    const section = within(suggestSection());
    await section.findByRole("row", { name: /demo-two/ });
    await user.selectOptions(section.getByLabelText("demo-two 원격 고르기"), "fork");
    await user.selectOptions(section.getByLabelText("demo-two 구분"), "회사");
    await user.click(section.getByRole("checkbox", { name: "demo-two 고르기" }));
    expect(section.getByRole("button", { name: "고른 것 등록" })).toBeEnabled();

    await user.click(section.getByRole("button", { name: "demo-two 숨기기" }));
    await waitFor(() =>
      expect(section.queryByRole("row", { name: /demo-two/ })).not.toBeInTheDocument(),
    );
    await user.click(section.getByRole("button", { name: "숨긴 것 보기 (1)" }));
    await user.click(section.getByRole("button", { name: "demo-two 다시 보이기" }));

    // 돌아온 줄은 고르지 않은 채이고, 구분은 추정한 값, 원격은 아직 고르지 않은 것입니다.
    const row = within(await section.findByRole("row", { name: /demo-two/ }));
    await waitFor(() => expect(row.getByLabelText("demo-two 원격 고르기")).toBeEnabled());
    expect(row.getByLabelText("demo-two 원격 고르기")).toHaveValue("");
    expect(row.getByLabelText("demo-two 구분")).toHaveValue("personal");
    expect(row.getByRole("checkbox", { name: "demo-two 고르기" })).not.toBeChecked();
    expect(section.getByRole("button", { name: "고른 것 등록" })).toBeDisabled();
  });

  it("adds and removes a scan folder", async () => {
    const user = userEvent.setup();
    let roots = ["~/code"];
    const refusal = "폴더가 아닙니다: ~/nope";
    const { bodies, writes, calls } = renderSettings(
      () => ({ ...EMPTY_CONFIG, roots }),
      suggestions({ candidates: [] }, (method, path, body) => {
        if (method === "POST" && path === "/api/suggest/roots") {
          const folder = (body as { path: string }).path;
          if (folder === "~/nope") return { status: 400, body: { error: refusal } };
          roots = [...roots, folder];
          return { status: 204 };
        }
        if (method === "DELETE" && path.startsWith("/api/suggest/roots?")) {
          roots = [];
          return { status: 204 };
        }
      }),
    );
    const section = within(suggestSection());
    expect(await section.findByText(/훑는 폴더:/)).toBeInTheDocument();
    expect(section.getByText("~/code")).toBeInTheDocument();

    // 더하기: 눌러야 칸이 보입니다. 거절은 칸 아래에 보이고 목록은 그대로입니다.
    expect(section.queryByLabelText("훑을 폴더")).not.toBeInTheDocument();
    await user.click(section.getByRole("button", { name: "폴더 더하기" }));
    await user.type(section.getByLabelText("훑을 폴더"), "~/nope");
    await user.click(section.getByRole("button", { name: "더하기" }));
    expect(await section.findByText(refusal)).toHaveClass("text-sev-urgent");
    expect(section.getByText("~/code")).toBeInTheDocument();

    await user.clear(section.getByLabelText("훑을 폴더"));
    await user.type(section.getByLabelText("훑을 폴더"), "~/work");
    const reads = () => calls.filter((c) => c === "GET /api/suggestions").length;
    const before = reads();
    await user.click(section.getByRole("button", { name: "더하기" }));
    expect(await section.findByText("~/work")).toBeInTheDocument();
    expect(section.queryByLabelText("훑을 폴더")).not.toBeInTheDocument();
    // 폴더를 더하면 추천도 다시 불러옵니다.
    expect(reads()).toBe(before + 1);

    await user.click(section.getByRole("button", { name: "훑는 폴더 빼기: ~/code" }));
    await waitFor(() => expect(section.queryByText("~/code")).not.toBeInTheDocument());
    expect(writes()).toEqual([
      "POST /api/suggest/roots",
      "POST /api/suggest/roots",
      `DELETE /api/suggest/roots?path=${encodeURIComponent("~/code")}`,
    ]);
    expect(bodies()[1].body).toEqual({ path: "~/work" });
  });

  it("names a scan folder that no longer exists", async () => {
    renderSettings(
      () => ({ ...EMPTY_CONFIG, roots: ["~/gone"] }),
      suggestions({ candidates: [], missingRoots: ["~/gone"] }),
    );
    expect(
      await within(suggestSection()).findByText("폴더를 찾을 수 없습니다: ~/gone"),
    ).toBeInTheDocument();
  });

  it("shows the server's message when the list cannot be loaded", async () => {
    renderSettings(config(), (method, path) =>
      method === "GET" && path === "/api/suggestions"
        ? { status: 500, body: { error: "설정 파일을 읽지 못했습니다" } }
        : undefined,
    );
    expect(
      await within(suggestSection()).findByText("설정 파일을 읽지 못했습니다"),
    ).toBeInTheDocument();
  });
});
