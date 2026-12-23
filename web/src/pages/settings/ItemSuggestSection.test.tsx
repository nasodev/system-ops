import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { EMPTY_CONFIG, holdReply, type FakeHandler } from "../../test/fakeServer";
import { itemCandidate, itemView, projectView } from "../../test/fixtures";
import { renderSettings } from "../../test/settingsHarness";
import type { ConfigResponse, ItemCandidate, ItemSuggestionsResponse } from "../../types";

const CLAUDE = itemCandidate({
  kind: "program",
  name: "claude",
  key: "claude",
  scope: null,
  path: null,
  remoteName: null,
  remote: null,
});
const KIT = itemCandidate({ skills: 2 });
const LOCAL = itemCandidate({
  name: "demo-local",
  group: "noRemote",
  key: "~/tools/demo-local",
  path: "~/tools/demo-local",
  remoteName: null,
  remote: null,
});
const OWN = itemCandidate({
  kind: "skill",
  name: "demo-own-skill",
  group: "notTarget",
  key: "demo-own-skill",
  path: null,
  remoteName: null,
  remote: null,
  note: "직접 만든 폴더라 올릴 원본이 없습니다",
});
const SKILL = itemCandidate({
  kind: "skill",
  name: "demo-skill",
  key: "demo-skill",
  path: null,
  remoteName: null,
  remote: null,
});

// 도구 후보의 칸과 단추 이름표 앞부분입니다. (종류, 이름, 폴더)
const KIT_LABEL = "도구 demo-kit ~/tools/demo-kit";
const LOCAL_LABEL = "도구 demo-local ~/tools/demo-local";

function suggestSection() {
  return screen.getByRole("region", { name: "항목 추천" });
}

type State = { candidates: ItemCandidate[]; missingRoots?: string[]; warnings?: string[] };

// 항목 추천을 서버가 지금 가진 목록으로 답하는 틀입니다. 시험이 state를 바꾸면 다음 읽기에 반영됩니다.
function suggestions(state: State, more: FakeHandler = () => undefined): FakeHandler {
  return (method, path, body) => {
    const custom = more(method, path, body);
    if (custom) return custom;
    if (method === "GET" && path === "/api/item-suggestions") {
      const answer: ItemSuggestionsResponse = {
        candidates: state.candidates,
        missingRoots: state.missingRoots ?? [],
        warnings: state.warnings ?? [],
      };
      return { body: answer };
    }
  };
}

// 숨기기(POST /api/item-suggest/hidden)에 답하고, 숨긴 후보를 다음 읽기부터 숨긴 것으로 보이는 틀입니다.
function hideCandidate(state: State): FakeHandler {
  return (method, path, body) => {
    if (method === "POST" && path === "/api/item-suggest/hidden") {
      const { key } = body as { key: string };
      state.candidates = state.candidates.map((c) => (c.key === key ? { ...c, hidden: true } : c));
      return { status: 204 };
    }
  };
}

const config =
  (overrides: Partial<ConfigResponse> = {}) =>
  () => ({ ...EMPTY_CONFIG, ...overrides });

describe("ItemSuggestSection", () => {
  it("세 묶음을 수와 함께 보이고 대상 아님에는 고르는 칸이 없다", async () => {
    renderSettings(config(), suggestions({ candidates: [CLAUDE, KIT, LOCAL, OWN] }));
    const section = within(suggestSection());

    const upgradable = within(await section.findByRole("table", { name: "올릴 수 있음 (2)" }));
    const noRemote = within(section.getByRole("table", { name: "원격이 없음 (1)" }));
    const notTarget = within(section.getByRole("table", { name: "대상 아님 (1)" }));
    expect(section.getAllByRole("heading", { level: 3 }).map((h) => h.textContent)).toEqual([
      "올릴 수 있음 (2)",
      "원격이 없음 (1)",
      "대상 아님 (1)",
    ]);

    // 프로그램: 종류와 이름, 고르는 칸은 있고 구분을 고르는 칸은 없습니다.
    const claude = within(upgradable.getByRole("row", { name: /^프로그램 claude\b/ }));
    expect(claude.getByRole("checkbox", { name: "프로그램 claude 고르기" })).toBeEnabled();
    expect(claude.queryByRole("combobox")).not.toBeInTheDocument();
    expect(claude.getByRole("button", { name: "프로그램 claude 숨기기" })).toBeInTheDocument();

    // 도구: 폴더, 원격 주소, 딸린 스킬 수, 구분
    const kit = within(upgradable.getByRole("row", { name: /^도구 demo-kit\b/ }));
    expect(kit.getByText("~/tools/demo-kit")).toBeInTheDocument();
    expect(kit.getByText("https://example.com/demo/demo-kit.git")).toBeInTheDocument();
    expect(kit.getByText("스킬 2개")).toBeInTheDocument();
    expect(kit.getByLabelText(`${KIT_LABEL} 구분`)).toHaveValue("company");

    const local = within(noRemote.getByRole("row", { name: /^도구 demo-local\b/ }));
    expect(local.getByRole("checkbox", { name: `${LOCAL_LABEL} 고르기` })).toBeEnabled();
    expect(local.getByText("~/tools/demo-local")).toBeInTheDocument();
    expect(local.queryByText(/스킬 \d+개/)).not.toBeInTheDocument();

    // 대상 아님: 고르는 칸 없이 까닭을 보입니다.
    const own = within(notTarget.getByRole("row", { name: /^스킬 demo-own-skill\b/ }));
    expect(own.queryByRole("checkbox")).not.toBeInTheDocument();
    expect(own.queryByRole("combobox")).not.toBeInTheDocument();
    expect(own.getByText("직접 만든 폴더라 올릴 원본이 없습니다")).toBeInTheDocument();
  });

  it("origin이 아닌 원격과 견주는 도구 후보는 원격 주소 앞에 그 원격 이름을 보인다", async () => {
    const backup = itemCandidate({
      name: "demo-backup",
      key: "~/tools/demo-backup",
      path: "~/tools/demo-backup",
      remoteName: "backup",
      remote: "https://example.com/demo/demo-backup.git",
    });
    renderSettings(config(), suggestions({ candidates: [KIT, backup] }));
    const section = within(suggestSection());

    const row = within(await section.findByRole("row", { name: /^도구 demo-backup\b/ }));
    const remoteName = row.getByText("원격 backup");
    const address = row.getByText("https://example.com/demo/demo-backup.git");
    expect(
      remoteName.compareDocumentPosition(address) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    // origin과 견주는 후보는 그대로 원격 주소만 보입니다.
    const kit = within(section.getByRole("row", { name: /^도구 demo-kit\b/ }));
    expect(kit.getByText("https://example.com/demo/demo-kit.git")).toBeInTheDocument();
    expect(kit.queryByText(/^원격 /)).not.toBeInTheDocument();
  });

  it("이름이 같은 도구 후보 둘은 폴더로 가린 이름표로 칸과 단추를 찾는다", async () => {
    const first = itemCandidate({ key: "~/tools-a/demo-kit", path: "~/tools-a/demo-kit" });
    const second = itemCandidate({ key: "~/tools-b/demo-kit", path: "~/tools-b/demo-kit" });
    renderSettings(config(), suggestions({ candidates: [first, second, SKILL] }));
    const section = within(suggestSection());
    await section.findByRole("table", { name: "올릴 수 있음 (3)" });

    for (const folder of ["~/tools-a/demo-kit", "~/tools-b/demo-kit"]) {
      const label = `도구 demo-kit ${folder}`;
      const checkbox = section.getByRole("checkbox", { name: `${label} 고르기` });
      const row = within(checkbox.closest("tr") as HTMLElement);
      expect(row.getByText(folder)).toBeInTheDocument();
      expect(row.getByRole("combobox", { name: `${label} 구분` })).toBeInTheDocument();
      expect(row.getByRole("button", { name: `${label} 숨기기` })).toBeInTheDocument();
    }
    // 도구가 아닌 후보의 이름표는 그대로 종류와 이름입니다.
    expect(section.getByRole("checkbox", { name: "스킬 demo-skill 고르기" })).toBeInTheDocument();
  });

  it("후보가 하나도 없으면 그렇게 알린다", async () => {
    renderSettings(config(), suggestions({ candidates: [] }));
    const section = within(suggestSection());
    expect(await section.findByText("추천할 항목이 없습니다")).toBeInTheDocument();
    expect(section.queryByRole("table")).not.toBeInTheDocument();
    expect(section.getByRole("button", { name: "고른 것 등록" })).toBeDisabled();
  });

  it("고른 것을 차례로 등록하고, 거절된 줄에 까닭을 보인다", async () => {
    const user = userEvent.setup();
    const state: State = { candidates: [KIT, SKILL] };
    const reason = "이미 있는 항목입니다: skill/demo-skill";
    const { bodies, writes } = renderSettings(
      config(),
      suggestions(state, (method, path, body) => {
        if (method === "POST" && path === "/api/items") {
          const { kind } = body as { kind: string };
          if (kind === "skill") return { status: 400, body: { error: reason } };
          state.candidates = state.candidates.filter((c) => c !== KIT);
          return { status: 201, body: itemView({ kind: "tool", name: "demo-kit" }) };
        }
      }),
    );
    const section = within(suggestSection());
    await section.findByRole("row", { name: /^도구 demo-kit\b/ });
    await user.click(section.getByRole("checkbox", { name: `${KIT_LABEL} 고르기` }));
    await user.click(section.getByRole("checkbox", { name: "스킬 demo-skill 고르기" }));
    await user.selectOptions(section.getByLabelText("스킬 demo-skill 구분"), "개인");
    await user.click(section.getByRole("button", { name: "고른 것 등록" }));

    // 줄 순서대로 하나씩 보냅니다.
    await waitFor(() => expect(writes()).toHaveLength(2));
    expect(writes()).toEqual(["POST /api/items", "POST /api/items"]);
    expect(bodies().map((b) => b.body)).toEqual([
      { kind: "tool", path: "~/tools/demo-kit", scope: "company", remote: "origin" },
      { kind: "skill", name: "demo-skill", scope: "personal" },
    ]);

    // 등록된 줄은 빠지고, 거절된 줄은 까닭과 함께 고른 채로 남습니다.
    await waitFor(() =>
      expect(section.queryByRole("row", { name: /^도구 demo-kit\b/ })).not.toBeInTheDocument(),
    );
    const skill = within(section.getByRole("row", { name: /^스킬 demo-skill\b/ }));
    expect(skill.getByText(reason)).toHaveClass("text-sev-urgent");
    expect(skill.getByRole("checkbox")).toBeChecked();
    expect(skill.getByLabelText("스킬 demo-skill 구분")).toHaveValue("personal");
  });

  it("회사로 잠긴 후보는 구분을 고를 수 없고 회사로 보낸다", async () => {
    const user = userEvent.setup();
    const locked = itemCandidate({
      kind: "claude-plugin",
      name: "demo-other@demo-market",
      key: "demo-other@demo-market",
      scope: "company",
      scopeLocked: true,
      path: null,
      remoteName: null,
      remote: null,
    });
    const { bodies } = renderSettings(
      config(),
      suggestions({ candidates: [locked] }, (method, path) =>
        method === "POST" && path === "/api/items" ? { status: 201, body: {} } : undefined,
      ),
    );
    const section = within(suggestSection());
    const row = within(
      await section.findByRole("row", { name: /^Claude 플러그인 demo-other@demo-market\b/ }),
    );
    expect(row.queryByRole("combobox")).not.toBeInTheDocument();
    expect(row.getByText("회사")).toBeInTheDocument();
    await user.click(row.getByRole("checkbox"));
    await user.click(section.getByRole("button", { name: "고른 것 등록" }));
    await waitFor(() => expect(bodies()).toHaveLength(1));
    expect(bodies()[0]).toEqual({
      call: "POST /api/items",
      body: { kind: "claude-plugin", name: "demo-other@demo-market", scope: "company" },
    });
  });

  it("조사가 개인으로 정한 도구 후보는 개인으로 보이고 그대로 보내며, 회사로 바꾸면 회사로 보낸다", async () => {
    const user = userEvent.setup();
    // 개인이던 옛 항목을 잇는 후보처럼, 조사가 구분을 개인으로 정해 준 도구 후보입니다. (잠기지 않음)
    const personal = itemCandidate({ scope: "personal" });
    // 서버는 등록해도 후보를 목록에 남겨, 같은 줄을 한 번 더 등록해 봅니다.
    const { bodies } = renderSettings(
      config(),
      suggestions({ candidates: [personal] }, (method, path) =>
        method === "POST" && path === "/api/items" ? { status: 201, body: {} } : undefined,
      ),
    );
    const section = within(suggestSection());
    const row = within(await section.findByRole("row", { name: /^도구 demo-kit\b/ }));
    const scope = row.getByLabelText(`${KIT_LABEL} 구분`);
    expect(scope).toHaveValue("personal");
    expect(scope).toHaveDisplayValue("개인");

    // 구분을 고르지 않고 등록하면 조사가 정한 개인으로 보냅니다.
    await user.click(row.getByRole("checkbox", { name: `${KIT_LABEL} 고르기` }));
    await user.click(section.getByRole("button", { name: "고른 것 등록" }));
    await waitFor(() => expect(bodies()).toHaveLength(1));
    expect(bodies()[0]).toEqual({
      call: "POST /api/items",
      body: { kind: "tool", path: "~/tools/demo-kit", scope: "personal", remote: "origin" },
    });

    // 회사로 바꾸면 회사로 보냅니다.
    const checkbox = row.getByRole("checkbox", { name: `${KIT_LABEL} 고르기` });
    await waitFor(() => expect(checkbox).toBeEnabled());
    await user.click(checkbox);
    await user.selectOptions(row.getByLabelText(`${KIT_LABEL} 구분`), "회사");
    await user.click(section.getByRole("button", { name: "고른 것 등록" }));
    await waitFor(() => expect(bodies()).toHaveLength(2));
    expect(bodies()[1]).toEqual({
      call: "POST /api/items",
      body: { kind: "tool", path: "~/tools/demo-kit", scope: "company", remote: "origin" },
    });
  });

  it("이 장비를 등록하지 않았으면 프로그램 후보 옆에 그 안내가 보인다", async () => {
    const user = userEvent.setup();
    const note = "이 장비를 등록해야 점검됩니다";
    const { bodies } = renderSettings(
      config(),
      suggestions({ candidates: [{ ...CLAUDE, note }] }, (method, path) =>
        method === "POST" && path === "/api/items" ? { status: 201, body: {} } : undefined,
      ),
    );
    const section = within(suggestSection());
    const row = within(await section.findByRole("row", { name: /^프로그램 claude\b/ }));
    expect(row.getByText(note)).toBeInTheDocument();
    // 안내가 있어도 고를 수 있고, 프로그램은 구분 없이 보냅니다.
    await user.click(row.getByRole("checkbox", { name: "프로그램 claude 고르기" }));
    await user.click(section.getByRole("button", { name: "고른 것 등록" }));
    await waitFor(() => expect(bodies()).toHaveLength(1));
    expect(bodies()[0].body).toEqual({ kind: "program", name: "claude" });
  });

  it("등록할 수 없는 후보는 고르는 칸을 막고 그 까닭을 보인다", async () => {
    const reason = "같은 이름의 도구가 이미 있습니다";
    renderSettings(config(), suggestions({ candidates: [{ ...KIT, cannotRegister: reason }] }));
    const row = within(
      await within(suggestSection()).findByRole("row", { name: /^도구 demo-kit\b/ }),
    );
    expect(row.getByRole("checkbox", { name: `${KIT_LABEL} 고르기` })).toBeDisabled();
    expect(row.getByText(reason)).toBeInTheDocument();
    expect(row.queryByRole("combobox")).not.toBeInTheDocument();
  });

  it("숨기기와 다시 보기가 숨긴 후보 API를 부른다", async () => {
    const user = userEvent.setup();
    const state: State = { candidates: [KIT, SKILL] };
    const { bodies, writes } = renderSettings(
      config(),
      suggestions(state, (method, path, body) => {
        if (method === "POST" && path === "/api/item-suggest/hidden") {
          const { key } = body as { key: string };
          state.candidates = state.candidates.map((c) =>
            c.key === key ? { ...c, hidden: true } : c,
          );
          return { status: 204 };
        }
        if (method === "DELETE" && path.startsWith("/api/item-suggest/hidden?")) {
          state.candidates = state.candidates.map((c) => ({ ...c, hidden: false }));
          return { status: 204 };
        }
      }),
    );
    const section = within(suggestSection());
    await section.findByRole("row", { name: /^도구 demo-kit\b/ });
    expect(section.queryByRole("button", { name: /숨긴 후보/ })).not.toBeInTheDocument();

    await user.click(section.getByRole("button", { name: `${KIT_LABEL} 숨기기` }));
    await waitFor(() =>
      expect(section.queryByRole("row", { name: /^도구 demo-kit\b/ })).not.toBeInTheDocument(),
    );
    expect(writes()).toEqual(["POST /api/item-suggest/hidden"]);
    expect(bodies()[0].body).toEqual({ kind: "tool", key: "~/tools/demo-kit" });
    expect(section.getByRole("heading", { name: "올릴 수 있음 (1)" })).toBeInTheDocument();

    // 켜면 숨긴 줄이 제 묶음에 다시 보기와 함께 보입니다. 숨긴 줄은 고를 수 없습니다.
    // 꺼져 있을 때는 숨긴 수가 이름에 있고, 켜면 이름이 바뀌고 펼친 단추(aria-expanded)가 됩니다.
    const toggle = section.getByRole("button", { name: "숨긴 후보 보기 (1)" });
    expect(toggle).toHaveAttribute("aria-expanded", "false");
    expect(section.queryByText("숨김")).not.toBeInTheDocument();
    await user.click(toggle);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(toggle).toHaveAccessibleName("숨긴 후보 감추기");
    const hidden = within(section.getByRole("row", { name: /^도구 demo-kit\b/ }));
    // 숨긴 줄에만 "숨김" 표시가 붙습니다.
    expect(hidden.getByText("숨김")).toBeInTheDocument();
    expect(section.getAllByText("숨김")).toHaveLength(1);
    expect(hidden.queryByRole("checkbox")).not.toBeInTheDocument();
    expect(hidden.queryByRole("button", { name: `${KIT_LABEL} 숨기기` })).not.toBeInTheDocument();
    await user.click(hidden.getByRole("button", { name: `${KIT_LABEL} 다시 보기` }));
    await waitFor(() => expect(writes()).toHaveLength(2));
    expect(writes()[1]).toBe(
      `DELETE /api/item-suggest/hidden?kind=tool&key=${encodeURIComponent("~/tools/demo-kit")}`,
    );
    const back = within(await section.findByRole("row", { name: /^도구 demo-kit\b/ }));
    expect(await back.findByRole("button", { name: `${KIT_LABEL} 숨기기` })).toBeInTheDocument();
    expect(section.queryByRole("button", { name: /숨긴 후보/ })).not.toBeInTheDocument();
  });

  it("숨기기·다시 보기·폴더 빼기가 끝나면 초점이 항목 추천 제목으로 간다", async () => {
    const user = userEvent.setup();
    const state: State = { candidates: [KIT, SKILL] };
    let itemRoots = ["~/tools"];
    renderSettings(
      () => ({ ...EMPTY_CONFIG, itemRoots }),
      suggestions(state, (method, path, body) => {
        if (method === "POST" && path === "/api/item-suggest/hidden") {
          const { key } = body as { key: string };
          state.candidates = state.candidates.map((c) =>
            c.key === key ? { ...c, hidden: true } : c,
          );
          return { status: 204 };
        }
        if (method === "DELETE" && path.startsWith("/api/item-suggest/hidden?")) {
          state.candidates = state.candidates.map((c) => ({ ...c, hidden: false }));
          return { status: 204 };
        }
        if (method === "DELETE" && path.startsWith("/api/item-suggest/roots?")) {
          itemRoots = [];
          return { status: 204 };
        }
      }),
    );
    const section = within(suggestSection());
    const heading = section.getByRole("heading", { name: "항목 추천" });
    await section.findByRole("row", { name: /^도구 demo-kit\b/ });

    // 누른 단추가 줄과 함께 사라져도 초점이 body로 떨어지지 않습니다.
    await user.click(section.getByRole("button", { name: `${KIT_LABEL} 숨기기` }));
    await waitFor(() =>
      expect(section.queryByRole("row", { name: /^도구 demo-kit\b/ })).not.toBeInTheDocument(),
    );
    await waitFor(() => expect(heading).toHaveFocus());

    await user.click(section.getByRole("button", { name: "숨긴 후보 보기 (1)" }));
    await user.click(section.getByRole("button", { name: `${KIT_LABEL} 다시 보기` }));
    await section.findByRole("button", { name: `${KIT_LABEL} 숨기기` });
    await waitFor(() => expect(heading).toHaveFocus());

    await user.click(section.getByRole("button", { name: "도구를 찾을 폴더 빼기: ~/tools" }));
    await waitFor(() => expect(section.queryByText("~/tools")).not.toBeInTheDocument());
    await waitFor(() => expect(heading).toHaveFocus());
  });

  it("제목으로 초점을 옮길 때 화면을 제목 쪽으로 움직이지 않는다", async () => {
    const user = userEvent.setup();
    const state: State = { candidates: [KIT, SKILL] };
    renderSettings(config(), suggestions(state, hideCandidate(state)));
    const section = within(suggestSection());
    const heading = section.getByRole("heading", { name: "항목 추천" });
    await section.findByRole("row", { name: /^도구 demo-kit\b/ });
    const focus = vi.spyOn(heading, "focus");

    await user.click(section.getByRole("button", { name: `${KIT_LABEL} 숨기기` }));
    await waitFor(() => expect(heading).toHaveFocus());
    expect(focus.mock.calls).toEqual([[{ preventScroll: true }]]);
    focus.mockRestore();
  });

  it("다시 불러오는 동안 다른 칸으로 옮긴 초점은 다시 불러온 뒤에도 그 칸에 남는다", async () => {
    const user = userEvent.setup();
    const state: State = { candidates: [KIT, SKILL] };
    const server = holdReply(
      suggestions(state, hideCandidate(state)),
      "GET",
      "/api/item-suggestions",
    );
    renderSettings(config(), server.handle);
    const section = within(suggestSection());
    const heading = section.getByRole("heading", { name: "항목 추천" });
    await section.findByRole("row", { name: /^도구 demo-kit\b/ });

    // 숨기기 뒤의 다시 읽기를 붙잡아 둡니다. (조사가 느린 장비)
    server.hold();
    await user.click(section.getByRole("button", { name: `${KIT_LABEL} 숨기기` }));
    await waitFor(() => expect(server.held()).toBe(true));

    // 그동안 등록한 항목의 새 도구 양식을 열어 폴더를 적기 시작합니다.
    const items = within(screen.getByRole("region", { name: "등록한 항목" }));
    await user.click(items.getByRole("button", { name: "새 도구" }));
    const folder = items.getByLabelText("폴더");
    await user.click(folder);
    await user.keyboard("~/tools/de");

    await act(async () => server.release());
    await waitFor(() =>
      expect(section.queryByRole("row", { name: /^도구 demo-kit\b/ })).not.toBeInTheDocument(),
    );
    await user.keyboard("mo-kit");
    expect(folder).toHaveFocus();
    expect(folder).toHaveValue("~/tools/demo-kit");
    expect(heading).not.toHaveFocus();
  });

  it("다시 불러오는 동안 연 항목 수정 대화상자는 다시 불러온 뒤에도 초점을 지키고 Esc로 닫힌다", async () => {
    const user = userEvent.setup();
    const state: State = { candidates: [KIT, SKILL] };
    const tool = itemView({
      kind: "tool",
      name: "demo-tools",
      scope: "company",
      path: "~/tools/demo-tools",
    });
    const server = holdReply(
      suggestions(state, hideCandidate(state)),
      "GET",
      "/api/item-suggestions",
    );
    renderSettings(config({ items: [tool] }), server.handle);
    const section = within(suggestSection());
    await section.findByRole("row", { name: /^도구 demo-kit\b/ });

    server.hold();
    await user.click(section.getByRole("button", { name: `${KIT_LABEL} 숨기기` }));
    await waitFor(() => expect(server.held()).toBe(true));

    // 그동안 등록한 도구의 수정 대화상자를 열어 폴더를 고칩니다.
    const items = within(screen.getByRole("region", { name: "등록한 항목" }));
    await user.click(items.getByRole("button", { name: "도구 demo-tools 수정" }));
    const dialog = await screen.findByRole("dialog", { name: "항목 수정" });
    const folder = within(dialog).getByLabelText("폴더");
    await user.click(folder);
    await user.keyboard("{End}/x");

    await act(async () => server.release());
    await waitFor(() =>
      expect(section.queryByRole("row", { name: /^도구 demo-kit\b/ })).not.toBeInTheDocument(),
    );
    expect(folder).toHaveFocus();
    expect(dialog).toContainElement(document.activeElement as HTMLElement);
    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog", { name: "항목 수정" })).not.toBeInTheDocument();
  });

  it("고른 후보를 숨겼다 다시 보이면 고르지 않은 채로 돌아온다", async () => {
    const user = userEvent.setup();
    const state: State = { candidates: [KIT, SKILL] };
    renderSettings(
      config(),
      suggestions(state, (method, path, body) => {
        if (method === "POST" && path === "/api/item-suggest/hidden") {
          const { key } = body as { key: string };
          state.candidates = state.candidates.map((c) =>
            c.key === key ? { ...c, hidden: true } : c,
          );
          return { status: 204 };
        }
        if (method === "DELETE" && path.startsWith("/api/item-suggest/hidden?")) {
          state.candidates = state.candidates.map((c) => ({ ...c, hidden: false }));
          return { status: 204 };
        }
      }),
    );
    const section = within(suggestSection());
    await section.findByRole("row", { name: /^도구 demo-kit\b/ });
    await user.click(section.getByRole("checkbox", { name: `${KIT_LABEL} 고르기` }));
    await user.selectOptions(section.getByLabelText(`${KIT_LABEL} 구분`), "개인");
    expect(section.getByRole("button", { name: "고른 것 등록" })).toBeEnabled();

    await user.click(section.getByRole("button", { name: `${KIT_LABEL} 숨기기` }));
    await waitFor(() =>
      expect(section.queryByRole("row", { name: /^도구 demo-kit\b/ })).not.toBeInTheDocument(),
    );
    await user.click(section.getByRole("button", { name: "숨긴 후보 보기 (1)" }));
    await user.click(section.getByRole("button", { name: `${KIT_LABEL} 다시 보기` }));

    // 돌아온 줄은 고르지 않은 채이고, 구분도 조사가 정한 기본값입니다. 고른 것이 없으니 등록 단추는 막혀 있습니다.
    const checkbox = await section.findByRole("checkbox", { name: `${KIT_LABEL} 고르기` });
    await waitFor(() => expect(checkbox).toBeEnabled());
    expect(checkbox).not.toBeChecked();
    expect(section.getByLabelText(`${KIT_LABEL} 구분`)).toHaveValue("company");
    expect(section.getByRole("button", { name: "고른 것 등록" })).toBeDisabled();
  });

  it("숨긴 후보 감추기를 누르면 숨긴 줄이 다시 사라지고 단추가 처음 이름으로 돌아온다", async () => {
    const user = userEvent.setup();
    renderSettings(config(), suggestions({ candidates: [{ ...KIT, hidden: true }, SKILL] }));
    const section = within(suggestSection());
    await user.click(await section.findByRole("button", { name: "숨긴 후보 보기 (1)" }));
    expect(section.getByRole("row", { name: /^도구 demo-kit\b/ })).toBeInTheDocument();

    await user.click(section.getByRole("button", { name: "숨긴 후보 감추기" }));
    expect(section.queryByRole("row", { name: /^도구 demo-kit\b/ })).not.toBeInTheDocument();
    expect(section.getByRole("button", { name: "숨긴 후보 보기 (1)" })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
  });

  it("숨긴 후보가 모두 돌아오면 보기가 꺼져, 다음에 숨긴 줄은 바로 사라진다", async () => {
    const user = userEvent.setup();
    const state: State = { candidates: [{ ...KIT, hidden: true }, SKILL] };
    renderSettings(
      config(),
      suggestions(state, (method, path, body) => {
        if (method === "DELETE" && path.startsWith("/api/item-suggest/hidden?")) {
          state.candidates = state.candidates.map((c) => ({ ...c, hidden: false }));
          return { status: 204 };
        }
        return hideCandidate(state)(method, path, body);
      }),
    );
    const section = within(suggestSection());
    await user.click(await section.findByRole("button", { name: "숨긴 후보 보기 (1)" }));
    await user.click(section.getByRole("button", { name: `${KIT_LABEL} 다시 보기` }));
    await section.findByRole("button", { name: `${KIT_LABEL} 숨기기` });
    expect(section.queryByRole("button", { name: /숨긴 후보/ })).not.toBeInTheDocument();

    // 단추가 없는 동안 켜진 채로 남지 않습니다. 다른 줄을 숨기면 그 줄은 사라지고 단추는 꺼진 채로 돌아옵니다.
    await user.click(section.getByRole("button", { name: "스킬 demo-skill 숨기기" }));
    await waitFor(() =>
      expect(section.queryByRole("row", { name: /^스킬 demo-skill\b/ })).not.toBeInTheDocument(),
    );
    expect(section.getByRole("button", { name: "숨긴 후보 보기 (1)" })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    expect(section.queryByText("숨김")).not.toBeInTheDocument();
  });

  it("숨긴 후보가 남아 있으면 하나를 다시 보여도 보기는 켜진 채이고 단추의 수가 준다", async () => {
    const user = userEvent.setup();
    const state: State = {
      candidates: [{ ...KIT, hidden: true }, { ...SKILL, hidden: true }, CLAUDE],
    };
    renderSettings(
      config(),
      suggestions(state, (method, path) => {
        if (method === "DELETE" && path.startsWith("/api/item-suggest/hidden?")) {
          const key = new URLSearchParams(path.split("?")[1]).get("key");
          state.candidates = state.candidates.map((c) =>
            c.key === key ? { ...c, hidden: false } : c,
          );
          return { status: 204 };
        }
      }),
    );
    const section = within(suggestSection());
    await user.click(await section.findByRole("button", { name: "숨긴 후보 보기 (2)" }));
    await user.click(section.getByRole("button", { name: `${KIT_LABEL} 다시 보기` }));
    await section.findByRole("button", { name: `${KIT_LABEL} 숨기기` });

    // 스킬은 아직 숨긴 채라 보기는 켜져 있고, 그 줄이 표시와 함께 그대로 보입니다.
    const toggle = section.getByRole("button", { name: "숨긴 후보 감추기" });
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    const skill = within(section.getByRole("row", { name: /^스킬 demo-skill\b/ }));
    expect(skill.getByText("숨김")).toBeInTheDocument();
    expect(section.getAllByText("숨김")).toHaveLength(1);

    await user.click(toggle);
    expect(section.getByRole("button", { name: "숨긴 후보 보기 (1)" })).toHaveAttribute(
      "aria-expanded",
      "false",
    );
  });

  it("거절된 후보가 다시 불러온 목록에서 등록할 수 없게 되면 거절된 까닭은 지우고 조사의 까닭만 보인다", async () => {
    const user = userEvent.setup();
    const refused = "같은 이름의 도구이(가) 이미 있습니다";
    const blocked = "같은 이름의 도구가 이미 있습니다";
    const state: State = { candidates: [KIT, SKILL] };
    renderSettings(
      config(),
      suggestions(state, (method, path, body) => {
        if (method === "POST" && path === "/api/items") {
          const { kind } = body as { kind: string };
          if (kind === "tool") {
            state.candidates = state.candidates.map((c) =>
              c === KIT ? { ...c, cannotRegister: blocked } : c,
            );
            return { status: 400, body: { error: refused } };
          }
          return { status: 400, body: { error: "이미 있는 항목입니다: skill/demo-skill" } };
        }
      }),
    );
    const section = within(suggestSection());
    await section.findByRole("row", { name: /^도구 demo-kit\b/ });
    await user.click(section.getByRole("checkbox", { name: `${KIT_LABEL} 고르기` }));
    await user.click(section.getByRole("checkbox", { name: "스킬 demo-skill 고르기" }));
    await user.click(section.getByRole("button", { name: "고른 것 등록" }));

    const kit = within(section.getByRole("row", { name: /^도구 demo-kit\b/ }));
    expect(await kit.findByText(blocked)).toBeInTheDocument();
    expect(kit.queryByText(refused)).not.toBeInTheDocument();
    expect(kit.getByRole("checkbox")).not.toBeChecked();
    // 아직 고를 수 있는 줄은 거절된 까닭과 고른 표시를 그대로 둡니다.
    const skill = within(section.getByRole("row", { name: /^스킬 demo-skill\b/ }));
    expect(skill.getByText("이미 있는 항목입니다: skill/demo-skill")).toBeInTheDocument();
    expect(skill.getByRole("checkbox")).toBeChecked();
  });

  it("도구를 찾을 폴더를 더하고 뺀다", async () => {
    const user = userEvent.setup();
    let itemRoots = ["~/tools"];
    const refusal = "폴더가 아닙니다: ~/nope";
    const { bodies, writes, calls } = renderSettings(
      () => ({ ...EMPTY_CONFIG, itemRoots }),
      suggestions({ candidates: [] }, (method, path, body) => {
        if (method === "POST" && path === "/api/item-suggest/roots") {
          const folder = (body as { path: string }).path;
          if (folder === "~/nope") return { status: 400, body: { error: refusal } };
          itemRoots = [...itemRoots, folder];
          return { status: 204 };
        }
        if (method === "DELETE" && path.startsWith("/api/item-suggest/roots?")) {
          itemRoots = itemRoots.filter((root) => root !== "~/tools");
          return { status: 204 };
        }
      }),
    );
    const section = within(suggestSection());
    expect(await section.findByText("추천할 항목이 없습니다")).toBeInTheDocument();
    expect(section.getByText("도구를 찾을 폴더:")).toBeInTheDocument();
    expect(section.getByText("~/tools")).toBeInTheDocument();

    await user.click(section.getByRole("button", { name: "폴더 더하기" }));
    await user.type(section.getByLabelText("도구를 찾을 폴더"), "~/nope");
    await user.click(section.getByRole("button", { name: "더하기" }));
    expect(await section.findByText(refusal)).toHaveClass("text-sev-urgent");

    await user.clear(section.getByLabelText("도구를 찾을 폴더"));
    await user.type(section.getByLabelText("도구를 찾을 폴더"), "~/work");
    const reads = () => calls.filter((c) => c === "GET /api/item-suggestions").length;
    const before = reads();
    await user.click(section.getByRole("button", { name: "더하기" }));
    expect(await section.findByText("~/work")).toBeInTheDocument();
    expect(section.queryByLabelText("도구를 찾을 폴더")).not.toBeInTheDocument();
    // 폴더를 더하면 항목 추천도 다시 불러옵니다.
    expect(reads()).toBe(before + 1);

    await user.click(section.getByRole("button", { name: "도구를 찾을 폴더 빼기: ~/tools" }));
    await waitFor(() => expect(section.queryByText("~/tools")).not.toBeInTheDocument());
    expect(writes()).toEqual([
      "POST /api/item-suggest/roots",
      "POST /api/item-suggest/roots",
      `DELETE /api/item-suggest/roots?path=${encodeURIComponent("~/tools")}`,
    ]);
    expect(bodies()[1].body).toEqual({ path: "~/work" });
  });

  it("조사의 경고와 찾을 수 없는 폴더를 보인다", async () => {
    const warning = "Claude 설치 기록을 읽지 못해 Claude 플러그인을 추천하지 못했습니다";
    renderSettings(
      () => ({ ...EMPTY_CONFIG, itemRoots: ["~/gone"] }),
      suggestions({ candidates: [KIT], missingRoots: ["~/gone"], warnings: [warning] }),
    );
    const section = within(suggestSection());
    const missing = await section.findByText("폴더를 찾을 수 없습니다: ~/gone");
    const warned = section.getByText(warning);
    expect(missing).toHaveClass("text-muted-foreground");
    expect(warned).toHaveClass("text-muted-foreground");
    // 구역 아래(후보 표 뒤)에 보입니다.
    const table = section.getByRole("table");
    expect(table.compareDocumentPosition(missing) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(table.compareDocumentPosition(warned) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("목록을 불러오지 못하면 서버의 글을 보인다", async () => {
    renderSettings(config(), (method, path) =>
      method === "GET" && path === "/api/item-suggestions"
        ? { status: 500, body: { error: "설정 파일을 읽지 못했습니다" } }
        : undefined,
    );
    expect(
      await within(suggestSection()).findByText("설정 파일을 읽지 못했습니다"),
    ).toBeInTheDocument();
  });

  it("항목이나 프로젝트를 등록·삭제하면 다시 불러온다", async () => {
    const user = userEvent.setup();
    let items = [itemView({ name: "node" })];
    const { calls } = renderSettings(
      () => ({ ...EMPTY_CONFIG, items, projects: [projectView()] }),
      suggestions({ candidates: [] }, (method, path) => {
        if (method === "DELETE" && path.startsWith("/api/items?")) {
          items = [];
          return { status: 204 };
        }
        if (method === "DELETE" && path.startsWith("/api/projects/")) return { status: 204 };
      }),
    );
    const reads = () => calls.filter((c) => c === "GET /api/item-suggestions").length;
    await within(suggestSection()).findByText("추천할 항목이 없습니다");
    const before = reads();

    await user.click(screen.getByRole("button", { name: "프로그램 node 삭제" }));
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "삭제" }),
    );
    await waitFor(() => expect(reads()).toBe(before + 1));

    await user.click(screen.getByRole("button", { name: "demo-blog 삭제" }));
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "삭제" }),
    );
    await waitFor(() => expect(reads()).toBe(before + 2));
  });
});
