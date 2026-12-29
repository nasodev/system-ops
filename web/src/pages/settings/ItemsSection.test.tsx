import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { ApiError } from "../../api";
import { SOURCE_HINT_EMPTY } from "../../lib/items";
import { EMPTY_CONFIG, holdReply } from "../../test/fakeServer";
import { KNOWN_SOURCES, deviceView, itemView } from "../../test/fixtures";
import { renderSettings } from "../../test/settingsHarness";
import type { ConfigResponse, DeviceView, ItemView } from "../../types";
import { OPINION_TEXT } from "./texts";

const MAC = deviceView({ name: "demo-mac", isThis: true });
const MINI = deviceView({ name: "demo-mini", ssh: "demo-mini" });
const SERVER = deviceView({ name: "demo-server", kind: "server", scope: "personal" });

// 이 장비(demo-mac)를 등록해 둔 설정이 기본입니다. 장비가 없으면 새 프로그램 양식의 등록 단추가 꺼집니다.
function configWith(items: ItemView[], devices: DeviceView[] = [MAC]): ConfigResponse {
  return {
    ...EMPTY_CONFIG,
    items,
    devices,
    thisDevice: devices.find((d) => d.isThis)?.name ?? null,
  };
}

function itemsSection() {
  return screen.getByRole("region", { name: "등록한 항목" });
}

const NODE = itemView({ name: "node" });
const CLI = itemView({ name: "demo-cli", command: "demo", source: "github:example/demo-cli" });
const TOOLS = itemView({
  kind: "tool",
  name: "demo-tools",
  scope: "personal",
  path: "~/tools/demo-tools",
  skills: 2,
});
const PLUGIN = itemView({
  kind: "claude-plugin",
  name: "demo-plugin@demo-market",
  scope: "company",
  scopeLocked: true,
});
const SKILL = itemView({ kind: "skill", name: "demo-skill", scope: "company" });
const TO_ALLOW = "system-ops item edit program 'demo-cli' --device 'demo-mac' --update allow";
const TO_AUTO = "system-ops item edit program 'demo-on' --device 'demo-mac' --update auto";
const OFF = itemView({
  name: "demo-cli",
  device: "demo-mac",
  update: "notify",
  opinionCommand: TO_ALLOW,
});
const ON = itemView({
  name: "demo-on",
  device: "demo-mac",
  update: "allow",
  opinionCommand: TO_AUTO,
});
const rowOf = (name: string) =>
  within(within(itemsSection()).getByRole("row", { name: new RegExp(`^demo-mac ${name}\\b`) }));

describe("ItemsSection", () => {
  it("프로그램의 구분은 —이고 도구는 딸린 스킬 수를 보인다", () => {
    renderSettings(() => configWith([NODE, CLI, TOOLS, PLUGIN, SKILL]));
    const section = within(itemsSection());
    expect(section.getByText("(5)")).toBeInTheDocument();
    expect(section.getAllByRole("columnheader").map((h) => h.textContent)).toEqual([
      "장비",
      "종류",
      "이름",
      "구분",
      "자세히",
      "수정",
      "삭제",
    ]);
    const cells = (name: RegExp) =>
      within(section.getByRole("row", { name }))
        .getAllByRole("cell")
        .map((c) => c.textContent);

    // 프로그램: 구분은 —, 명령과 읽는 곳은 적었을 때만 보입니다. 업데이트 방식은 서버가 준 글이 늘 보입니다.
    expect(cells(/^— 프로그램 node\b/).slice(0, 5)).toEqual([
      "—",
      "프로그램",
      "node",
      "—",
      "업데이트 방식 자동 업데이트",
    ]);
    const cli = within(section.getByRole("row", { name: /^— 프로그램 demo-cli\b/ }));
    expect(cells(/^— 프로그램 demo-cli\b/)[3]).toBe("—");
    expect(cli.getByText("demo", { selector: "code" })).toBeInTheDocument();
    expect(cli.getByText("github:example/demo-cli")).toBeInTheDocument();

    // 도구: 구분, 폴더, 딸린 스킬 수
    const tools = within(section.getByRole("row", { name: /^— 도구 demo-tools\b/ }));
    expect(tools.getByText("개인")).toBeInTheDocument();
    expect(tools.getByText("~/tools/demo-tools")).toBeInTheDocument();
    expect(tools.getByText("스킬 2개")).toBeInTheDocument();

    // 그 밖의 종류는 구분만 보입니다. 딸린 스킬이 없으면 스킬 수도 없습니다.
    expect(cells(/^— Claude 플러그인 demo-plugin@demo-market\b/).slice(0, 5)).toEqual([
      "—",
      "Claude 플러그인",
      "demo-plugin@demo-market",
      "🔒회사",
      "",
    ]);
    expect(cells(/^— 스킬 demo-skill\b/).slice(0, 5)).toEqual([
      "—",
      "스킬",
      "demo-skill",
      "🔒회사",
      "",
    ]);
    expect(section.queryByText(/스킬 0개/)).not.toBeInTheDocument();
  });

  it("원격 이름을 적어 둔 도구는 폴더 옆에 견주는 원격을 보인다", () => {
    const backup = itemView({
      kind: "tool",
      name: "demo-kit",
      scope: "company",
      path: "~/tools/demo-kit",
      remote: "backup",
    });
    renderSettings(() => configWith([TOOLS, backup]));
    const section = within(itemsSection());
    const kit = within(section.getByRole("row", { name: /^— 도구 demo-kit\b/ }));
    const folder = kit.getByText("~/tools/demo-kit");
    const remote = kit.getByText("원격 backup");
    expect(folder.compareDocumentPosition(remote) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    // 원격 이름이 없는 도구는 origin과 견주므로 더 보이는 것이 없습니다.
    const tools = within(section.getByRole("row", { name: /^— 도구 demo-tools\b/ }));
    expect(tools.getByText("~/tools/demo-tools")).toBeInTheDocument();
    expect(tools.queryByText(/^원격 /)).not.toBeInTheDocument();
  });

  it("회사로 잠긴 항목은 수정에서 구분을 고를 수 없다", async () => {
    const user = userEvent.setup();
    const { writes } = renderSettings(() => configWith([PLUGIN]));
    await user.click(
      screen.getByRole("button", { name: "Claude 플러그인 demo-plugin@demo-market 수정" }),
    );
    const dialog = within(await screen.findByRole("dialog"));
    expect(dialog.getByText("Claude 플러그인 demo-plugin@demo-market")).toBeInTheDocument();
    // 고르는 칸이 없고 회사 글자만 보입니다.
    expect(dialog.queryByRole("combobox")).not.toBeInTheDocument();
    expect(dialog.queryByLabelText("구분")).not.toBeInTheDocument();
    expect(dialog.getByText("구분")).toBeInTheDocument();
    expect(dialog.getByText("회사")).toBeInTheDocument();
    // 바꿀 것이 없으니 저장해도 보내지 않고 닫힙니다.
    await user.click(dialog.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(writes()).toEqual([]);
  });

  it("수정은 종류가 고칠 수 있는 칸만 보이고 바뀐 칸만 보낸다", async () => {
    const user = userEvent.setup();
    const odd = itemView({ kind: "claude-plugin", name: "a b@demo-market", scope: "company" });
    let items: ItemView[] = [CLI, TOOLS, odd];
    const { bodies, writes } = renderSettings(
      () => configWith(items),
      (method, path, body) => {
        if (method === "PUT" && path.startsWith("/api/items?")) {
          const edit = body as Partial<ItemView>;
          items = items.map((item) =>
            path.endsWith(encodeURIComponent(item.name)) ? { ...item, ...edit } : item,
          );
          return { body: {} };
        }
      },
    );

    // 프로그램: 명령과 읽는 곳만. 비우면 null입니다.
    await user.click(screen.getByRole("button", { name: "프로그램 demo-cli 수정" }));
    let dialog = within(await screen.findByRole("dialog"));
    expect(dialog.getByLabelText("명령 (없으면 이름)")).toHaveValue("demo");
    expect(dialog.getByLabelText("최신을 읽는 곳 (선택)")).toHaveValue("github:example/demo-cli");
    expect(dialog.queryByText("구분")).not.toBeInTheDocument();
    expect(dialog.queryByLabelText("폴더")).not.toBeInTheDocument();
    await user.clear(dialog.getByLabelText("명령 (없으면 이름)"));
    await user.click(dialog.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(writes()).toEqual(["PUT /api/items?kind=program&name=demo-cli"]);
    expect(bodies()[0].body).toEqual({ command: null });

    // 도구: 구분·폴더·원격 이름만
    await user.click(screen.getByRole("button", { name: "도구 demo-tools 수정" }));
    dialog = within(await screen.findByRole("dialog"));
    expect(dialog.getByLabelText("구분")).toHaveValue("personal");
    expect(dialog.getByLabelText("폴더")).toHaveValue("~/tools/demo-tools");
    expect(dialog.getByLabelText("원격 이름 (없으면 origin)")).toHaveValue("");
    expect(dialog.queryByLabelText("명령 (없으면 이름)")).not.toBeInTheDocument();
    // 폴더는 비울 수 없습니다.
    await user.clear(dialog.getByLabelText("폴더"));
    await user.click(dialog.getByRole("button", { name: "저장" }));
    expect(dialog.getByText("폴더를 입력하세요")).toBeInTheDocument();
    expect(dialog.getByLabelText("폴더")).toHaveFocus();
    expect(writes()).toHaveLength(1);
    await user.type(dialog.getByLabelText("폴더"), "~/tools/demo-tools");
    await user.selectOptions(dialog.getByLabelText("구분"), "회사");
    await user.type(dialog.getByLabelText("원격 이름 (없으면 origin)"), "upstream");
    await user.click(dialog.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(writes()[1]).toBe("PUT /api/items?kind=tool&name=demo-tools");
    expect(bodies()[1].body).toEqual({ scope: "company", remote: "upstream" });

    // 이름에 빈칸과 @가 있어도 쿼리로 가리킵니다.
    await user.click(screen.getByRole("button", { name: "Claude 플러그인 a b@demo-market 수정" }));
    dialog = within(await screen.findByRole("dialog"));
    expect(dialog.queryByLabelText("폴더")).not.toBeInTheDocument();
    await user.selectOptions(dialog.getByLabelText("구분"), "개인");
    await user.click(dialog.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(writes()).toHaveLength(3));
    expect(writes()[2]).toBe("PUT /api/items?kind=claude-plugin&name=a%20b%40demo-market");
    expect(bodies()[2].body).toEqual({ scope: "personal" });
  });

  it("고치기가 거절되면 대화상자에 까닭을 보이고 열어 둔다", async () => {
    const user = userEvent.setup();
    const refusal = "회사 마켓플레이스의 것은 개인으로 등록할 수 없습니다";
    renderSettings(
      () => configWith([SKILL]),
      (method) => (method === "PUT" ? { status: 400, body: { error: refusal } } : undefined),
    );
    await user.click(screen.getByRole("button", { name: "스킬 demo-skill 수정" }));
    const dialog = within(await screen.findByRole("dialog"));
    await user.selectOptions(dialog.getByLabelText("구분"), "개인");
    await user.click(dialog.getByRole("button", { name: "저장" }));
    expect(await dialog.findByText(refusal)).toHaveClass("text-sev-urgent");
    expect(dialog.getByLabelText("구분")).toHaveValue("personal");
  });

  it("새 도구는 폴더가 비면 보내지 않고, 채우면 POST /api/items로 보낸다", async () => {
    const user = userEvent.setup();
    let items: ItemView[] = [];
    let attempts = 0;
    const refusal = "그 이름의 원격이 없습니다: upstream";
    const { bodies, writes } = renderSettings(
      () => configWith(items),
      (method, path) => {
        if (method === "POST" && path === "/api/items") {
          attempts += 1;
          if (attempts === 1) return { status: 400, body: { error: refusal } };
          items = [itemView({ kind: "tool", name: "demo-kit", scope: "company", path: "~/k" })];
          return { status: 201, body: items[0] };
        }
      },
    );
    const section = within(itemsSection());
    expect(section.queryByLabelText("폴더")).not.toBeInTheDocument();
    await user.click(section.getByRole("button", { name: "새 도구" }));

    // 폴더가 비어 있으면 보내지 않고 그 칸으로 초점이 갑니다.
    await user.click(section.getByRole("button", { name: "도구 등록" }));
    expect(section.getByText("폴더를 입력하세요")).toBeInTheDocument();
    expect(section.getByLabelText("폴더")).toHaveFocus();
    expect(writes()).toEqual([]);

    expect(section.getByLabelText("구분")).toHaveValue("company");
    expect(section.getByLabelText("이름 (없으면 폴더 이름)")).toHaveValue("");
    await user.type(section.getByLabelText("폴더"), "~/tools/demo-kit");
    await user.type(section.getByLabelText("원격 이름 (없으면 origin)"), "upstream");
    await user.click(section.getByRole("button", { name: "도구 등록" }));
    expect(await section.findByText(refusal)).toHaveClass("text-sev-urgent");
    expect(section.getByLabelText("폴더")).toHaveValue("~/tools/demo-kit");

    await user.clear(section.getByLabelText("원격 이름 (없으면 origin)"));
    await user.selectOptions(section.getByLabelText("구분"), "개인");
    await user.type(section.getByLabelText("이름 (없으면 폴더 이름)"), "demo");
    await user.click(section.getByRole("button", { name: "도구 등록" }));
    expect(await section.findByRole("row", { name: /^— 도구 demo-kit\b/ })).toBeInTheDocument();
    expect(section.queryByLabelText("폴더")).not.toBeInTheDocument();
    expect(writes()).toEqual(["POST /api/items", "POST /api/items"]);
    expect(bodies().map((b) => b.body)).toEqual([
      { kind: "tool", path: "~/tools/demo-kit", scope: "company", remote: "upstream" },
      { kind: "tool", path: "~/tools/demo-kit", name: "demo", scope: "personal" },
    ]);
  });

  it("새 도구의 원격 이름을 비우면 보내지 않고, origin이 없어 거절되면 그 까닭을 양식 아래에 보인다", async () => {
    const user = userEvent.setup();
    const refusal = "origin 원격이 없습니다. 견줄 원격의 이름을 적으세요: backup";
    const { bodies, writes } = renderSettings(
      () => configWith([]),
      (method, path) =>
        method === "POST" && path === "/api/items"
          ? { status: 400, body: { error: refusal } }
          : undefined,
    );
    const section = within(itemsSection());
    await user.click(section.getByRole("button", { name: "새 도구" }));
    expect(section.getByLabelText("원격 이름 (없으면 origin)")).toHaveValue("");
    await user.type(section.getByLabelText("폴더"), "~/tools/demo-kit");
    await user.click(section.getByRole("button", { name: "도구 등록" }));

    // 거절된 까닭은 다른 거절처럼 양식 아래에 빨간 글로 보이고 초점을 받습니다. 양식은 값을 그대로 두고 열려 있습니다.
    const shown = await section.findByText(refusal);
    expect(shown).toHaveClass("text-sev-urgent");
    expect(shown).toHaveFocus();
    expect(section.getByLabelText("폴더")).toHaveValue("~/tools/demo-kit");
    expect(section.getByLabelText("원격 이름 (없으면 origin)")).toHaveValue("");
    // 원격 이름 칸이 비어 있으니 remote 없이 보냈습니다.
    expect(writes()).toEqual(["POST /api/items"]);
    expect(bodies()[0].body).toEqual({ kind: "tool", path: "~/tools/demo-kit", scope: "company" });
  });

  it("새 프로그램은 이름·명령·읽는 곳을 보낸다", async () => {
    const user = userEvent.setup();
    let items: ItemView[] = [];
    const { bodies, writes } = renderSettings(
      () => configWith(items),
      (method, path, body) => {
        if (method === "POST" && path === "/api/items") {
          const { name } = body as { name: string };
          items = [...items, itemView({ name })];
          return { status: 201, body: items[items.length - 1] };
        }
      },
    );
    const section = within(itemsSection());
    await user.click(section.getByRole("button", { name: "새 프로그램" }));
    // 새 도구 양식의 칸은 없습니다.
    expect(section.queryByLabelText("폴더")).not.toBeInTheDocument();

    await user.click(section.getByRole("button", { name: "프로그램 등록" }));
    expect(section.getByText("이름을 입력하세요")).toBeInTheDocument();
    expect(section.getByLabelText("이름")).toHaveFocus();
    expect(writes()).toEqual([]);

    expect(section.getByLabelText("최신을 읽는 곳 (선택)")).toHaveAttribute(
      "placeholder",
      "github:example/demo-tool",
    );
    await user.type(section.getByLabelText("이름"), "demo-tool");
    await user.type(section.getByLabelText("명령 (없으면 이름)"), "demo");
    await user.type(section.getByLabelText("최신을 읽는 곳 (선택)"), "github:example/demo-tool");
    await user.click(section.getByRole("button", { name: "프로그램 등록" }));
    expect(
      await section.findByRole("row", { name: /^— 프로그램 demo-tool\b/ }),
    ).toBeInTheDocument();
    expect(section.queryByLabelText("명령 (없으면 이름)")).not.toBeInTheDocument();

    // 이름만 적으면 이름만 보냅니다.
    await user.click(section.getByRole("button", { name: "새 프로그램" }));
    await user.type(section.getByLabelText("이름"), "demo-other");
    await user.click(section.getByRole("button", { name: "프로그램 등록" }));
    await waitFor(() => expect(writes()).toHaveLength(2));
    expect(bodies().map((b) => b.body)).toEqual([
      {
        kind: "program",
        name: "demo-tool",
        command: "demo",
        source: "github:example/demo-tool",
      },
      { kind: "program", name: "demo-other" },
    ]);
  });

  it("삭제는 DELETE /api/items?kind=…&name=…로 보낸다", async () => {
    const user = userEvent.setup();
    const odd = itemView({ kind: "claude-plugin", name: "a b@demo/market", scope: "company" });
    let items: ItemView[] = [odd, NODE];
    const { writes } = renderSettings(
      () => configWith(items),
      (method, path) => {
        if (method === "DELETE" && path.startsWith("/api/items?")) {
          items = items.filter((item) => item !== odd);
          return { status: 204 };
        }
      },
    );
    await user.click(screen.getByRole("button", { name: "Claude 플러그인 a b@demo/market 삭제" }));
    const dialog = within(await screen.findByRole("dialog"));
    expect(dialog.getByText("항목 삭제")).toBeInTheDocument();
    expect(
      dialog.getByText(
        "a b@demo/market 항목을 등록에서 뺍니다. 폴더와 설치된 것은 지우지 않습니다.",
      ),
    ).toBeInTheDocument();
    expect(writes()).toEqual([]);

    await user.click(dialog.getByRole("button", { name: "삭제" }));
    await waitFor(() =>
      expect(
        within(itemsSection()).queryByRole("row", { name: /a b@demo\/market/ }),
      ).not.toBeInTheDocument(),
    );
    expect(writes()).toEqual(["DELETE /api/items?kind=claude-plugin&name=a%20b%40demo%2Fmarket"]);
    // 같은 이름의 다른 종류는 그대로이고, 초점은 구역 제목으로 갑니다.
    expect(within(itemsSection()).getByRole("row", { name: /^— 프로그램 node\b/ })).toBeVisible();
    expect(within(itemsSection()).getByRole("heading", { name: "등록한 항목" })).toHaveFocus();
  });

  it("등록한 항목이 없으면 그렇게 알린다", () => {
    renderSettings(() => configWith([]));
    const section = within(itemsSection());
    expect(section.getByText("등록한 항목이 없습니다")).toBeInTheDocument();
    expect(section.queryByRole("table")).not.toBeInTheDocument();
    expect(section.getByRole("button", { name: "새 도구" })).toBeInTheDocument();
    expect(section.getByRole("button", { name: "새 프로그램" })).toBeInTheDocument();
  });

  it("새 프로그램은 고른 장비를 보낸다", async () => {
    const user = userEvent.setup();
    let items: ItemView[] = [];
    const { bodies } = renderSettings(
      () => configWith(items, [MAC, MINI, SERVER]),
      (method, path, body) => {
        if (method === "POST" && path === "/api/items") {
          const { name, device } = body as { name: string; device?: string };
          items = [...items, itemView({ name, device: device ?? "demo-mac" })];
          return { status: 201, body: items[items.length - 1] };
        }
      },
    );
    // 두 제목 아래의 글입니다. 이 장비가 아닌 장비에는 프로그램만 등록한다는 것을 알립니다.
    expect(
      within(itemsSection()).getByText(
        "도구, Claude 플러그인, 마켓플레이스, 스킬은 이 장비 것만 등록합니다. 다른 장비에는 프로그램만 등록할 수 있습니다.",
      ),
    ).toBeInTheDocument();
    expect(
      within(screen.getByRole("region", { name: "항목 추천" })).getByText(
        '추천은 이 장비에서 찾은 것입니다. 다른 장비의 프로그램은 "새 프로그램"에서 장비를 골라 등록하세요.',
      ),
    ).toBeInTheDocument();
    const section = within(itemsSection());
    await user.click(section.getByRole("button", { name: "새 프로그램" }));
    const device = section.getByLabelText("장비");
    const command = section.getByLabelText("명령 (없으면 이름)");

    // 장비 칸이 맨 앞이고 이 장비가 골라져 있습니다. 서버도 고를 수 있습니다.
    expect(
      device.compareDocumentPosition(section.getByLabelText("이름")) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(device).toHaveValue("demo-mac");
    expect(
      within(device)
        .getAllByRole("option")
        .map((o) => o.textContent),
    ).toEqual(["demo-mac (이 장비)", "demo-mini", "demo-server (ssh 별칭 없음)"]);
    await user.selectOptions(device, "demo-server");
    expect(device).toHaveAccessibleDescription(
      "고른 장비는 ssh 별칭이 없어, 등록해도 읽지 않습니다.",
    );
    expect(command).toHaveAccessibleDescription("경로를 적으면 그 장비에 있는 경로입니다.");
    await user.selectOptions(device, "demo-mini");
    expect(device).not.toHaveAttribute("aria-describedby");
    expect(command).toHaveAccessibleDescription("경로를 적으면 그 장비에 있는 경로입니다.");

    await user.type(section.getByLabelText("이름"), "node");
    await user.click(section.getByRole("button", { name: "프로그램 등록" }));
    expect(
      await section.findByRole("row", { name: /^demo-mini 프로그램 node\b/ }),
    ).toBeInTheDocument();
    expect(bodies()).toEqual([
      { call: "POST /api/items", body: { kind: "program", name: "node", device: "demo-mini" } },
    ]);
  });

  it("이 장비를 고르면 device를 보내지 않는다", async () => {
    const user = userEvent.setup();
    const { bodies } = renderSettings(
      () => configWith([], [MAC, MINI]),
      (method, path) =>
        method === "POST" && path === "/api/items"
          ? { status: 201, body: itemView({ name: "node", device: "demo-mac" }) }
          : undefined,
    );
    const section = within(itemsSection());
    await user.click(section.getByRole("button", { name: "새 프로그램" }));
    const device = section.getByLabelText("장비");
    const command = section.getByLabelText("명령 (없으면 이름)");

    // 이 장비를 고른 동안에는 두 칸 아래에 글이 없습니다.
    expect(device).not.toHaveAttribute("aria-describedby");
    expect(command).not.toHaveAttribute("aria-describedby");
    await user.selectOptions(device, "demo-mini");
    expect(command).toHaveAccessibleDescription("경로를 적으면 그 장비에 있는 경로입니다.");
    await user.selectOptions(device, "demo-mac");
    expect(command).not.toHaveAttribute("aria-describedby");

    await user.type(section.getByLabelText("이름"), "node");
    await user.click(section.getByRole("button", { name: "프로그램 등록" }));
    await waitFor(() => expect(bodies()).toHaveLength(1));
    expect(bodies()[0]).toEqual({
      call: "POST /api/items",
      body: { kind: "program", name: "node" },
    });
  });

  it("이 장비가 없으면 장비를 고를 때까지 등록 단추가 꺼진다", async () => {
    const user = userEvent.setup();
    // 등록한 장비가 없으면 장비 칸이 꺼지고, 이름을 적어도 등록 단추가 꺼져 있습니다.
    const empty = renderSettings(() => configWith([], []));
    let section = within(itemsSection());
    await user.click(section.getByRole("button", { name: "새 프로그램" }));
    let device = section.getByLabelText("장비");
    let register = section.getByRole("button", { name: "프로그램 등록" });
    expect(device).toBeDisabled();
    expect(device).toHaveAccessibleDescription("먼저 장비를 등록하세요.");
    await user.type(section.getByLabelText("이름"), "node");
    expect(register).toBeDisabled();
    empty.view.unmount();

    // 장비는 있지만 이 장비가 없으면 "장비를 고르세요"가 골라져 있고, 장비를 고르면 단추가 켜집니다.
    const { bodies } = renderSettings(
      () => configWith([], [MINI, SERVER]),
      (method, path) =>
        method === "POST" && path === "/api/items"
          ? { status: 201, body: itemView({ name: "node", device: "demo-mini" }) }
          : undefined,
    );
    section = within(itemsSection());
    await user.click(section.getByRole("button", { name: "새 프로그램" }));
    device = section.getByLabelText("장비");
    register = section.getByRole("button", { name: "프로그램 등록" });
    expect(device).toBeEnabled();
    expect(device).toHaveValue("");
    expect(
      within(device)
        .getAllByRole("option")
        .map((o) => o.textContent),
    ).toEqual(["장비를 고르세요", "demo-mini", "demo-server (ssh 별칭 없음)"]);
    await user.type(section.getByLabelText("이름"), "node");
    expect(register).toBeDisabled();
    await user.selectOptions(device, "demo-mini");
    expect(register).toBeEnabled();
    await user.click(register);
    await waitFor(() => expect(bodies()).toHaveLength(1));
    expect(bodies()[0]).toEqual({
      call: "POST /api/items",
      body: { kind: "program", name: "node", device: "demo-mini" },
    });
  });

  it("장비가 없을 때 연 양식은 장비 구역에서 이 장비를 등록하면 그 장비에 등록한다", async () => {
    const user = userEvent.setup();
    let devices: DeviceView[] = [];
    const { bodies } = renderSettings(
      () => configWith([], devices),
      (method, path) => {
        if (method === "POST" && path === "/api/devices") {
          devices = [MAC];
          return { status: 201, body: MAC };
        }
        if (method === "POST" && path === "/api/items") {
          return { status: 201, body: itemView({ name: "node", device: "demo-mac" }) };
        }
      },
    );
    const section = within(itemsSection());
    await user.click(section.getByRole("button", { name: "새 프로그램" }));
    const device = section.getByLabelText("장비");
    const register = section.getByRole("button", { name: "프로그램 등록" });
    expect(device).toHaveAccessibleDescription("먼저 장비를 등록하세요.");
    expect(register).toBeDisabled();

    // 양식을 열어 둔 채 칸 아래 글대로 장비 구역에서 이 장비를 등록합니다.
    const devicesSection = within(screen.getByRole("region", { name: "장비" }));
    await user.type(devicesSection.getByLabelText("이름"), "demo-mac");
    await user.click(devicesSection.getByRole("button", { name: "장비 등록" }));
    await waitFor(() => expect(device).toBeEnabled());

    // 칸에 보이는 이 장비가 고른 장비입니다. 이미 보이는 선택지는 브라우저에서 다시 골라도 change가 오지 않으므로, 고르지 않고 등록합니다.
    expect(
      within(device)
        .getAllByRole("option")
        .map((o) => o.textContent),
    ).toEqual(["demo-mac (이 장비)"]);
    expect(device).toHaveValue("demo-mac");
    expect(device).not.toHaveAttribute("aria-describedby");
    await user.type(section.getByLabelText("이름"), "node");
    expect(register).toBeEnabled();
    await user.click(register);
    await waitFor(() => expect(bodies()).toHaveLength(2));
    // 이 장비에 등록할 때는 device를 보내지 않습니다.
    expect(bodies()[1]).toEqual({
      call: "POST /api/items",
      body: { kind: "program", name: "node" },
    });
  });

  it("고른 다른 장비의 이름을 장비 구역에서 바꾸면 이 장비로 돌아가 그 장비에 등록한다", async () => {
    const user = userEvent.setup();
    // 다른 장비를 앞에 둡니다. 고른 값이 목록에서 사라지면 브라우저는 첫 선택지(이름을 바꾼 다른 장비)를 보이므로, 칸이 이 장비를 보이는지 가릴 수 있습니다.
    let devices: DeviceView[] = [MINI, MAC];
    const { bodies } = renderSettings(
      () => configWith([], devices),
      (method, path) => {
        if (method === "PUT" && path === "/api/devices/demo-mini") {
          devices = [{ ...MINI, name: "demo-mini2" }, MAC];
          return { body: devices[0] };
        }
        if (method === "POST" && path === "/api/items") {
          return { status: 201, body: itemView({ name: "node", device: "demo-mac" }) };
        }
      },
    );
    const section = within(itemsSection());
    await user.click(section.getByRole("button", { name: "새 프로그램" }));
    const device = section.getByLabelText("장비");
    expect(device).toHaveValue("demo-mac");
    await user.selectOptions(device, "demo-mini");
    await user.type(section.getByLabelText("이름"), "node");

    await user.click(
      within(screen.getByRole("region", { name: "장비" })).getByRole("button", {
        name: "demo-mini 수정",
      }),
    );
    const dialog = within(await screen.findByRole("dialog"));
    await user.clear(dialog.getByLabelText("이름"));
    await user.type(dialog.getByLabelText("이름"), "demo-mini2");
    await user.click(dialog.getByRole("button", { name: "저장" }));
    await waitFor(() =>
      expect(
        within(device)
          .getAllByRole("option")
          .map((o) => o.textContent),
      ).toEqual(["demo-mini2", "demo-mac (이 장비)"]),
    );

    // 고른 이름의 장비가 없어졌으므로 칸은 이 장비를 보이고, 적어 둔 이름은 그대로 이 장비에 등록합니다.
    expect(device).toHaveValue("demo-mac");
    expect(section.getByLabelText("이름")).toHaveValue("node");
    const register = section.getByRole("button", { name: "프로그램 등록" });
    expect(register).toBeEnabled();
    await user.click(register);
    await waitFor(() => expect(bodies()).toHaveLength(2));
    expect(bodies()[1]).toEqual({
      call: "POST /api/items",
      body: { kind: "program", name: "node" },
    });
  });

  it("같은 이름의 프로그램이 두 장비에 있으면 고른 줄의 장비로 지운다", async () => {
    const user = userEvent.setup();
    const onMac = itemView({ name: "node", device: "demo-mac" });
    const onMini = itemView({ name: "node", device: "demo-mini" });
    let items = [onMac, onMini];
    const { writes } = renderSettings(
      () => configWith(items, [MAC, MINI]),
      (method, path) => {
        if (method === "DELETE" && path === "/api/items?device=demo-mini&kind=program&name=node") {
          items = [onMac];
          return { status: 204 };
        }
      },
    );
    const section = within(itemsSection());
    expect(
      section.getByRole("button", { name: "demo-mac 프로그램 node 수정" }),
    ).toBeInTheDocument();
    await user.click(section.getByRole("button", { name: "demo-mini 프로그램 node 삭제" }));
    const dialog = within(await screen.findByRole("dialog"));
    // 지우기 글은 장비를 말하지 않습니다.
    expect(
      dialog.getByText("node 항목을 등록에서 뺍니다. 폴더와 설치된 것은 지우지 않습니다."),
    ).toBeInTheDocument();
    await user.click(dialog.getByRole("button", { name: "삭제" }));
    await waitFor(() =>
      expect(
        section.queryByRole("row", { name: /^demo-mini 프로그램 node\b/ }),
      ).not.toBeInTheDocument(),
    );
    expect(writes()).toEqual(["DELETE /api/items?device=demo-mini&kind=program&name=node"]);
    expect(section.getByRole("row", { name: /^demo-mac 프로그램 node\b/ })).toBeVisible();
  });

  it("이 장비의 줄이 먼저 오고 나머지는 설정 순서다", () => {
    const items = [
      itemView({ name: "demo-a", device: "demo-mini" }),
      itemView({ name: "demo-b" }),
      itemView({ name: "demo-c", device: "demo-mac" }),
      itemView({
        kind: "tool",
        name: "demo-tools",
        device: "demo-mac",
        scope: "personal",
        path: "~/tools/demo-tools",
      }),
      itemView({ name: "demo-d", device: "demo-server" }),
    ];
    // 머리 줄을 뺀 줄마다 앞 세 칸(장비, 종류, 이름)입니다.
    const order = () =>
      within(itemsSection())
        .getAllByRole("row")
        .slice(1)
        .map((row) =>
          within(row)
            .getAllByRole("cell")
            .slice(0, 3)
            .map((c) => c.textContent),
        );

    const { view } = renderSettings(() => configWith(items, [MAC, MINI, SERVER]));
    expect(order()).toEqual([
      ["demo-mac", "프로그램", "demo-c"],
      ["demo-mac", "도구", "demo-tools"],
      ["demo-mini", "프로그램", "demo-a"],
      ["—", "프로그램", "demo-b"],
      ["demo-server", "프로그램", "demo-d"],
    ]);
    view.unmount();

    // 이 장비가 없으면 설정 순서 그대로입니다.
    renderSettings(() =>
      configWith(
        items.filter((i) => i.device !== "demo-mac"),
        [MINI, SERVER],
      ),
    );
    expect(order()).toEqual([
      ["demo-mini", "프로그램", "demo-a"],
      ["—", "프로그램", "demo-b"],
      ["demo-server", "프로그램", "demo-d"],
    ]);
  });

  it("수정 대화상자 맨 위에 장비를 보인다", async () => {
    const user = userEvent.setup();
    const { writes } = renderSettings(
      () =>
        configWith(
          [
            itemView({ name: "node", device: "demo-mini", command: "node" }),
            itemView({ name: "demo-cli" }),
          ],
          [MAC, MINI],
        ),
      (method) => (method === "PUT" ? { body: {} } : undefined),
    );
    await user.click(screen.getByRole("button", { name: "demo-mini 프로그램 node 수정" }));
    let dialog = within(await screen.findByRole("dialog"));
    // 장비는 고를 수 없고 글로만 보이며, 명령 칸보다 위에 있습니다.
    expect(dialog.queryByRole("combobox")).not.toBeInTheDocument();
    expect(dialog.getByText("장비")).toBeInTheDocument();
    const command = dialog.getByLabelText("명령 (없으면 이름)");
    expect(
      dialog.getByText("demo-mini").compareDocumentPosition(command) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    await user.clear(command);
    await user.click(dialog.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(writes()).toEqual(["PUT /api/items?device=demo-mini&kind=program&name=node"]);

    // 장비가 정해지지 않은 항목은 —입니다.
    await user.click(screen.getByRole("button", { name: "프로그램 demo-cli 수정" }));
    dialog = within(await screen.findByRole("dialog"));
    expect(dialog.getByText("—")).toBeInTheDocument();
  });

  it("같은 이름의 프로그램이 두 장비에 있으면 고른 줄의 장비 것을 고친다", async () => {
    const user = userEvent.setup();
    // demo-mac 것을 앞에 둡니다. 종류와 이름만 맞추면 앞의 demo-mac 것을 열어 그 장비 것을 고치게 됩니다.
    const onMac = itemView({ name: "node", device: "demo-mac", command: "node" });
    const onMini = itemView({ name: "node", device: "demo-mini", command: "node" });
    const { writes } = renderSettings(
      () => configWith([onMac, onMini], [MAC, MINI]),
      (method) => (method === "PUT" ? { body: {} } : undefined),
    );
    await user.click(screen.getByRole("button", { name: "demo-mini 프로그램 node 수정" }));
    const dialog = within(await screen.findByRole("dialog"));
    expect(dialog.getByText("demo-mini")).toBeInTheDocument();
    expect(dialog.queryByText("demo-mac")).not.toBeInTheDocument();
    await user.clear(dialog.getByLabelText("명령 (없으면 이름)"));
    await user.click(dialog.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(writes()).toEqual(["PUT /api/items?device=demo-mini&kind=program&name=node"]);
  });

  it("다른 장비를 고르면 아직 등록하지 않은 이 장비의 프로그램 수와 모두 등록 단추를 보인다", async () => {
    const user = userEvent.setup();
    // 이 장비가 없으면 베낄 프로그램이 없어, 다른 장비를 골라도 아무것도 보이지 않습니다.
    const first = renderSettings(() =>
      configWith(
        [
          itemView({ name: "claude" }),
          itemView({ name: "codex" }),
          itemView({ name: "node", device: "demo-mini" }),
        ],
        [MINI, SERVER],
      ),
    );
    await user.click(within(itemsSection()).getByRole("button", { name: "새 프로그램" }));
    await user.selectOptions(within(itemsSection()).getByLabelText("장비"), "demo-server");
    expect(within(itemsSection()).queryByText(/아직 등록하지 않은 것이/)).not.toBeInTheDocument();
    expect(
      within(itemsSection()).queryByRole("button", { name: /모두 등록$/ }),
    ).not.toBeInTheDocument();
    first.view.unmount();

    renderSettings(() =>
      configWith(
        [
          itemView({ name: "claude", device: "demo-mac" }),
          itemView({ name: "codex", device: "demo-mac" }),
          itemView({ name: "node", device: "demo-mac" }),
          itemView({ name: "demo-cli", device: "demo-mac" }),
          itemView({
            kind: "tool",
            name: "demo-tools",
            device: "demo-mac",
            scope: "personal",
            path: "~/tools/demo-tools",
          }),
          itemView({ name: "demo-undecided" }),
          itemView({ name: "node", device: "demo-mini" }),
          itemView({ name: "demo-cli", device: "demo-mini" }),
        ],
        [MAC, MINI, SERVER],
      ),
    );
    const section = within(itemsSection());
    await user.click(section.getByRole("button", { name: "새 프로그램" }));
    const device = section.getByLabelText("장비");

    // 이 장비를 고른 동안에는 베낄 곳이 없습니다.
    expect(section.queryByRole("button", { name: /모두 등록$/ })).not.toBeInTheDocument();

    // 도구와 장비가 정해지지 않은 프로그램은 세지 않고, 이름은 앞의 둘만 보입니다.
    await user.selectOptions(device, "demo-server");
    expect(
      section.getByText(
        "이 장비에 등록한 프로그램 가운데 demo-server에 아직 등록하지 않은 것이 4개 있습니다: claude, codex, …",
      ),
    ).toBeInTheDocument();
    expect(section.getByRole("button", { name: "4개 모두 등록" })).toBeInTheDocument();

    // 그 장비에 이미 있는 이름은 뺍니다.
    await user.selectOptions(device, "demo-mini");
    expect(
      section.getByText(
        "이 장비에 등록한 프로그램 가운데 demo-mini에 아직 등록하지 않은 것이 2개 있습니다: claude, codex",
      ),
    ).toBeInTheDocument();
    expect(section.getByRole("button", { name: "2개 모두 등록" })).toBeInTheDocument();
    expect(section.queryByRole("button", { name: "4개 모두 등록" })).not.toBeInTheDocument();

    await user.selectOptions(device, "demo-mac");
    expect(section.queryByText(/아직 등록하지 않은 것이/)).not.toBeInTheDocument();
    expect(section.queryByRole("button", { name: /모두 등록$/ })).not.toBeInTheDocument();
  });

  it("모두 등록은 하나씩 보내고 첫 거절에서 멈춘다", async () => {
    const user = userEvent.setup();
    const refusal = "명령에는 프로그램 이름이나 경로 하나만 적습니다. 인자는 적을 수 없습니다.";
    let items: ItemView[] = [
      itemView({ name: "claude", device: "demo-mac" }),
      itemView({ name: "codex", device: "demo-mac", command: "codex --fast" }),
      itemView({ name: "demo-cli", device: "demo-mac" }),
    ];
    // codex는 처음에는 명령 규칙에, 다음에는 토큰에 걸려 거절됩니다. 그 밖의 이름은 등록합니다.
    let codexSent = 0;
    const server = holdReply(
      (method, path, body) => {
        if (method === "POST" && path === "/api/items") {
          const { name, device } = body as { name: string; device: string };
          if (name === "codex") {
            codexSent += 1;
            return codexSent === 1
              ? { status: 400, body: { error: refusal } }
              : { status: 401, body: { error: "토큰이 맞지 않습니다" } };
          }
          items = [...items, itemView({ name, device })];
          return { status: 201, body: items[items.length - 1] };
        }
      },
      "POST",
      "/api/items",
    );
    const { bodies, calls, fetchMock, reportError } = renderSettings(
      () => configWith(items, [MAC, MINI]),
      server.handle,
    );
    const section = within(itemsSection());
    await user.click(section.getByRole("button", { name: "새 프로그램" }));
    const device = section.getByLabelText("장비");
    await user.selectOptions(device, "demo-mini");
    const copy = section.getByRole("button", { name: "3개 모두 등록" });

    // 보내는 동안에는 단추를 aria-disabled로 막아 초점을 남기고, 장비 칸과 등록 단추도 끕니다. 다시 눌러도 더 보내지 않습니다.
    server.hold();
    await user.click(copy);
    await waitFor(() => expect(server.held()).toBe(true));
    expect(copy).toHaveAttribute("aria-disabled", "true");
    expect(copy).not.toBeDisabled();
    expect(copy).toHaveFocus();
    expect(device).toBeDisabled();
    expect(section.getByRole("button", { name: "프로그램 등록" })).toBeDisabled();
    await user.click(copy);
    expect(bodies()).toHaveLength(1);

    // codex가 거절되면 demo-cli는 보내지 않고, 몇 개를 등록했는지와 거절된 까닭을 빨간 글로 보입니다.
    await act(async () => server.release());
    const stopped = await section.findByText(
      "1개를 등록하고 멈췄습니다. codex: 명령에는 프로그램 이름이나 경로 하나만 적습니다. 인자는 적을 수 없습니다.",
    );
    expect(stopped).toHaveAttribute("role", "alert");
    expect(stopped).toHaveClass("text-sev-urgent");
    expect(stopped).toHaveFocus();
    // 명령에 /가 없으면 명령도 베낍니다.
    expect(bodies()).toEqual([
      { call: "POST /api/items", body: { kind: "program", name: "claude", device: "demo-mini" } },
      {
        call: "POST /api/items",
        body: { kind: "program", name: "codex", device: "demo-mini", command: "codex --fast" },
      },
    ]);
    // 다시 읽은 설정으로 남은 것을 다시 셉니다.
    expect(section.getByRole("button", { name: "2개 모두 등록" })).toBeInTheDocument();
    expect(
      section.getByText(
        "이 장비에 등록한 프로그램 가운데 demo-mini에 아직 등록하지 않은 것이 2개 있습니다: codex, demo-cli",
      ),
    ).toBeInTheDocument();
    expect(section.getByRole("row", { name: /^demo-mini 프로그램 claude\b/ })).toBeInTheDocument();
    expect(device).toBeEnabled();

    // 401(토큰 문제)은 글 없이 위쪽으로 넘기고, 설정을 다시 읽은 다음에 넘깁니다. (다시 읽기가 위쪽 오류를 지웁니다)
    await user.click(section.getByRole("button", { name: "2개 모두 등록" }));
    await waitFor(() => expect(reportError).toHaveBeenCalledTimes(1));
    const sent = reportError.mock.calls[0][0] as ApiError;
    expect(sent).toBeInstanceOf(ApiError);
    expect(sent.status).toBe(401);
    const lastRead = calls.lastIndexOf("GET /api/config");
    expect(fetchMock.mock.invocationCallOrder[lastRead]).toBeLessThan(
      reportError.mock.invocationCallOrder[0],
    );
    expect(bodies()).toHaveLength(3);
    expect(section.queryByText(/멈췄습니다/)).not.toBeInTheDocument();
  });

  it("모두 등록은 명령에 /가 있으면 명령을 베끼지 않는다", async () => {
    const user = userEvent.setup();
    let items: ItemView[] = [
      itemView({
        name: "demo-tool",
        device: "demo-mac",
        command: "/opt/demo/bin/demo-tool",
        source: "github:example/demo-tool",
      }),
      itemView({ name: "demo-cli", device: "demo-mac", command: "demo", source: "npm:demo-cli" }),
      itemView({ name: "demo-home", device: "demo-mac", command: "~/bin/demo-home" }),
    ];
    const { bodies } = renderSettings(
      () => configWith(items, [MAC, MINI]),
      (method, path, body) => {
        if (method === "POST" && path === "/api/items") {
          const { name, device } = body as { name: string; device: string };
          items = [...items, itemView({ name, device })];
          return { status: 201, body: items[items.length - 1] };
        }
      },
    );
    const section = within(itemsSection());
    await user.click(section.getByRole("button", { name: "새 프로그램" }));
    const device = section.getByLabelText("장비");
    await user.selectOptions(device, "demo-mini");
    await user.click(section.getByRole("button", { name: "3개 모두 등록" }));
    await section.findByText(/^3개를 등록했습니다\./);

    // 경로는 이 장비의 경로라 그 장비에서는 맞지 않을 수 있어 베끼지 않습니다. 읽는 곳은 그대로 베낍니다.
    expect(bodies().map((b) => b.body)).toEqual([
      {
        kind: "program",
        name: "demo-tool",
        device: "demo-mini",
        source: "github:example/demo-tool",
      },
      {
        kind: "program",
        name: "demo-cli",
        device: "demo-mini",
        command: "demo",
        source: "npm:demo-cli",
      },
      { kind: "program", name: "demo-home", device: "demo-mini" },
    ]);
  });

  it("모두 등록이 끝나면 등록한 수를 알린다", async () => {
    const user = userEvent.setup();
    let items: ItemView[] = [
      itemView({ name: "claude", device: "demo-mac" }),
      itemView({ name: "codex", device: "demo-mac" }),
    ];
    // ssh 별칭이 없는 다른 장비(demo-server)도 함께 둡니다. 끝난 글은 모두 등록한 그 장비의 별칭을 따르므로, 다른 장비를 보고 글을 고르면 여기서 틀립니다.
    const { calls, writes } = renderSettings(
      () => configWith(items, [MAC, MINI, SERVER]),
      (method, path, body) => {
        if (method === "POST" && path === "/api/items") {
          const { name, device } = body as { name: string; device: string };
          items = [...items, itemView({ name, device })];
          return { status: 201, body: items[items.length - 1] };
        }
      },
    );
    const section = within(itemsSection());
    await user.click(section.getByRole("button", { name: "새 프로그램" }));
    const device = section.getByLabelText("장비");
    await user.selectOptions(device, "demo-mini");
    await user.click(section.getByRole("button", { name: "2개 모두 등록" }));

    const done = await section.findByText(
      '2개를 등록했습니다. 위의 "지금 점검"을 누르면 그 장비에서 읽습니다. 그 장비에 없는 프로그램은 "없음"으로 보입니다.',
    );
    expect(done).toHaveAttribute("role", "status");
    expect(done).toHaveFocus();
    // 하나씩 보내고, 설정은 다 보낸 뒤에 한 번만 다시 읽습니다.
    expect(writes()).toEqual(["POST /api/items", "POST /api/items"]);
    expect(calls.filter((c) => c === "GET /api/config")).toHaveLength(1);
    expect(section.getByRole("row", { name: /^demo-mini 프로그램 claude\b/ })).toBeInTheDocument();
    expect(section.getByRole("row", { name: /^demo-mini 프로그램 codex\b/ })).toBeInTheDocument();
    // 남은 것이 없어 단추는 사라져도 끝난 글은 남고, 장비를 바꾸면 지워집니다.
    expect(section.queryByRole("button", { name: /모두 등록$/ })).not.toBeInTheDocument();
    expect(device).toHaveValue("demo-mini");
    await user.selectOptions(device, "demo-mac");
    expect(section.queryByText(/개를 등록했습니다\./)).not.toBeInTheDocument();
  });

  it("ssh 별칭이 없는 장비에 모두 등록하면 읽지 않는다고 알린다", async () => {
    const user = userEvent.setup();
    let items: ItemView[] = [
      itemView({ name: "claude", device: "demo-mac" }),
      itemView({ name: "codex", device: "demo-mac" }),
    ];
    // ssh 별칭이 있는 다른 장비(demo-mini)도 함께 둡니다. 끝난 글은 모두 등록한 그 장비의 별칭을 따르므로, 다른 장비를 보고 글을 고르면 여기서 틀립니다.
    const { writes } = renderSettings(
      () => configWith(items, [MAC, MINI, SERVER]),
      (method, path, body) => {
        if (method === "POST" && path === "/api/items") {
          const { name, device } = body as { name: string; device: string };
          items = [...items, itemView({ name, device })];
          return { status: 201, body: items[items.length - 1] };
        }
      },
    );
    const section = within(itemsSection());
    await user.click(section.getByRole("button", { name: "새 프로그램" }));
    await user.selectOptions(section.getByLabelText("장비"), "demo-server");
    await user.click(section.getByRole("button", { name: "2개 모두 등록" }));

    // ssh 별칭이 없는 장비는 점검해도 읽지 않으므로, "지금 점검"으로 읽는다고 하지 않고 읽게 하는 길을 알립니다.
    const done = await section.findByText(
      "2개를 등록했습니다. demo-server 장비는 ssh 별칭이 없어 읽지 않습니다. 등록 화면의 장비 수정에서 ssh 별칭을 적으면 다음 점검부터 읽습니다.",
    );
    expect(done).toHaveAttribute("role", "status");
    expect(done).toHaveFocus();
    expect(section.queryByText(/지금 점검/)).not.toBeInTheDocument();
    expect(writes()).toEqual(["POST /api/items", "POST /api/items"]);
  });

  it("새 프로그램 양식은 이름에 따라 읽는 곳 칸 아래의 글을 바꾼다", async () => {
    const user = userEvent.setup();
    renderSettings(() => ({ ...configWith([]), knownSources: KNOWN_SOURCES }));
    const section = within(itemsSection());
    await user.click(section.getByRole("button", { name: "새 프로그램" }));
    const source = () => section.getByLabelText("최신을 읽는 곳 (선택)");
    const rename = async (name: string) => {
      await user.clear(section.getByLabelText("이름"));
      await user.type(section.getByLabelText("이름"), name);
    };
    expect(source()).toHaveAccessibleDescription(
      "비우면 이름으로 정해진 곳에서 최신을 읽습니다. 이름을 적으면 그곳이 여기에 보입니다.",
    );
    await rename("node");
    expect(source()).toHaveAccessibleDescription("비우면 최신을 endoflife:nodejs에서 읽습니다.");
    await rename("claude");
    expect(source()).toHaveAccessibleDescription(
      "비우면 설치 방법에 따라 읽는 곳이 다릅니다. Claude 설치 프로그램이면 github:anthropics/claude-code, 그 밖은 npm:@anthropic-ai/claude-code입니다.",
    );
    await rename("demo-tool");
    expect(source()).toHaveAccessibleDescription(
      "이 이름으로는 최신을 읽는 곳을 모릅니다. 비우면 깔린 버전만 보입니다.",
    );
    // 읽는 곳 칸에 글을 적어도 같은 글이 남습니다.
    await user.type(source(), "npm:demo-tool");
    expect(source()).toHaveAccessibleDescription(
      "이 이름으로는 최신을 읽는 곳을 모릅니다. 비우면 깔린 버전만 보입니다.",
    );
    // 이름을 지우면 처음 글로 돌아옵니다.
    await user.clear(section.getByLabelText("이름"));
    expect(source()).toHaveAccessibleDescription(SOURCE_HINT_EMPTY);
  });

  it("항목 수정 대화상자는 그 항목의 이름에 맞는 글을 읽는 곳 칸 아래에 보인다", async () => {
    const user = userEvent.setup();
    const items = [
      itemView({ name: "node" }),
      // 읽는 곳을 이미 적어 둔 항목에도 비우면 어디서 읽는지가 보입니다.
      itemView({ name: "claude", source: "npm:@demo/claude" }),
      itemView({ name: "demo-tool" }),
    ];
    renderSettings(() => ({ ...configWith(items), knownSources: KNOWN_SOURCES }));
    const hints = [
      ["node", "비우면 최신을 endoflife:nodejs에서 읽습니다."],
      [
        "claude",
        "비우면 설치 방법에 따라 읽는 곳이 다릅니다. Claude 설치 프로그램이면 github:anthropics/claude-code, 그 밖은 npm:@anthropic-ai/claude-code입니다.",
      ],
      ["demo-tool", "이 이름으로는 최신을 읽는 곳을 모릅니다. 비우면 깔린 버전만 보입니다."],
    ];
    for (const [name, hint] of hints) {
      await user.click(screen.getByRole("button", { name: `프로그램 ${name} 수정` }));
      const dialog = within(await screen.findByRole("dialog"));
      const source = dialog.getByLabelText("최신을 읽는 곳 (선택)");
      // 이름을 고칠 수 없는 대화상자에서는 빈 이름의 글이 아니라 그 항목의 이름에 맞는 글이 나옵니다.
      expect(source).toHaveAccessibleDescription(hint);
      if (name === "claude") expect(source).toHaveValue("npm:@demo/claude");
      await user.click(dialog.getByRole("button", { name: "취소" }));
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    }
  });

  it("설정 응답에 읽는 곳 목록이 없으면 읽는 곳 칸 아래에 글을 내지 않는다", async () => {
    const user = userEvent.setup();
    // 이 화면보다 예전의 화면 서버가 준 설정처럼 knownSources 열쇠가 없습니다.
    const old: Partial<ConfigResponse> = configWith([itemView({ name: "node" })]);
    delete old.knownSources;
    renderSettings(() => old as ConfigResponse);
    // 프로그램 항목의 수정 대화상자가 열리고, 읽는 곳 칸에 도움말이 없습니다.
    await user.click(screen.getByRole("button", { name: "프로그램 node 수정" }));
    const dialog = within(await screen.findByRole("dialog"));
    expect(dialog.getByLabelText("최신을 읽는 곳 (선택)")).not.toHaveAccessibleDescription();
    await user.click(dialog.getByRole("button", { name: "취소" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    // 새 프로그램 양식의 이름 칸에 글자를 쳐도 양식이 그대로 있고, 읽는 곳 칸에 도움말이 없습니다.
    const section = within(itemsSection());
    await user.click(section.getByRole("button", { name: "새 프로그램" }));
    const source = () => section.getByLabelText("최신을 읽는 곳 (선택)");
    expect(source()).not.toHaveAccessibleDescription();
    await user.type(section.getByLabelText("이름"), "node");
    expect(section.getByLabelText("이름")).toHaveValue("node");
    expect(source()).not.toHaveAccessibleDescription();
  });

  it("프로그램 줄에 업데이트 방식과 바꾸는 명령을 복사 단추와 함께 보인다", () => {
    renderSettings(() =>
      configWith([
        OFF,
        ON,
        itemView({ kind: "skill", name: "demo-skill", scope: "company", device: "demo-mac" }),
      ]),
    );
    const off = rowOf("프로그램 demo-cli");
    expect([
      off.getByText("자동 업데이트"),
      off.getByText(TO_ALLOW),
      off.getByRole("button", { name: "복사" }),
    ]).toHaveLength(3);
    const on = rowOf("프로그램 demo-on");
    expect([on.getByText("자동 업데이트 (올려도 됨)"), on.getByText(TO_AUTO)]).toHaveLength(2);
    // 칸 이름은 업데이트 방식입니다.
    expect(off.getByText(/^업데이트 방식/)).toHaveTextContent("업데이트 방식 자동 업데이트");
    expect(off.queryByText(/의견/)).not.toBeInTheDocument();
    expect(rowOf("스킬 demo-skill").queryByText(/자동 업데이트|안내만/)).not.toBeInTheDocument();
  });

  it("바꾸는 명령이 없는 프로그램은 업데이트 방식만 보인다", () => {
    renderSettings(() =>
      configWith([itemView({ name: "demo-cli", device: "demo-mac", update: "allow" })]),
    );
    const row = rowOf("프로그램 demo-cli");
    expect(row.getByText("자동 업데이트 (올려도 됨)")).toBeInTheDocument();
    expect(row.queryByRole("button", { name: "복사" })).not.toBeInTheDocument();
  });

  it("수정 창에 업데이트 방식과 풀이 글과 바꾸는 명령을 보이고 업데이트 방식을 보내지 않는다", async () => {
    const user = userEvent.setup();
    const { bodies } = renderSettings(
      () => configWith([OFF]),
      (method) =>
        method === "PUT" ? { body: { ...OFF, command: "demo2", opinionsReverted: 0 } } : undefined,
    );
    await user.click(screen.getByRole("button", { name: "demo-mac 프로그램 demo-cli 수정" }));
    const dialog = within(await screen.findByRole("dialog"));
    expect([
      dialog.getByText("자동 업데이트"),
      dialog.getByText(OPINION_TEXT),
      dialog.getByText(TO_ALLOW),
    ]).toHaveLength(3);
    await user.type(dialog.getByLabelText("명령 (없으면 이름)"), "demo2");
    await user.click(dialog.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(bodies()[0].body).toEqual({ command: "demo2" });
  });

  it("항목을 고친 답의 돌린 수가 있으면 항목 구역에 알린다", async () => {
    const user = userEvent.setup();
    let reverted = 1;
    renderSettings(
      () => configWith([ON]),
      (method) =>
        method === "PUT"
          ? { body: { ...ON, update: "notify", opinionsReverted: reverted } }
          : undefined,
    );
    const edit = async () => {
      await user.click(screen.getByRole("button", { name: "demo-mac 프로그램 demo-on 수정" }));
      const dialog = within(await screen.findByRole("dialog"));
      await user.type(dialog.getByLabelText("명령 (없으면 이름)"), "x");
      await user.click(dialog.getByRole("button", { name: "저장" }));
      await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    };
    await edit();
    const note = within(itemsSection()).getByText(/^올려도 됨 1개가 꺼졌습니다\./);
    expect(note).toHaveAttribute("role", "status");
    reverted = 0;
    await edit();
    expect(
      within(itemsSection()).queryByText(/^올려도 됨 \d+개가 꺼졌습니다/),
    ).not.toBeInTheDocument();
  });

  it("수정 창의 업데이트 방식 풀이 글은 정해진 글 그대로다", () => {
    expect(OPINION_TEXT).toBe(
      "자동 업데이트면 봇이 급한지와 언제 올릴지를 정해 깝니다. 올려도 됨으로 두면 system-ops update --allowed와 프로그램 관리 화면의 올리기 단추도 이 항목을 올립니다. 안내만이면 봇은 알리기만 합니다. 언어 런타임은 적지 않으면 안내만이고, --update auto로 두면 봇이 올립니다. --update never로 잠그면 system-ops의 명령도 올리지 않습니다. 업데이트 방식은 터미널에서만 바꿉니다. 올려도 됨을 켤 때 터미널에 찍히는 장비와 들어가는 길이 맞는지 확인하세요. 터미널에서 직접 시킨 업데이트는 잠금만 아니면 이 값과 상관없이 됩니다. 올려도 됨인 항목은 화면 토큰을 가진 쪽도 아무 때나 올리게 할 수 있습니다.",
    );
  });

  it("항목 구역의 다음 저장이 시작되면 꺼진 수의 줄을 답이 오기 전에 지운다", async () => {
    const user = userEvent.setup();
    const line = /^올려도 됨 1개가 꺼졌습니다\./;
    const server = holdReply(
      (method, path, body) => {
        if (method === "PUT") return { body: { ...ON, update: "notify", opinionsReverted: 1 } };
        if (method === "POST" && path === "/api/items") {
          return { status: 201, body: itemView({ name: (body as { name: string }).name }) };
        }
      },
      "POST",
      "/api/items",
    );
    renderSettings(() => configWith([ON]), server.handle);
    await user.click(screen.getByRole("button", { name: "demo-mac 프로그램 demo-on 수정" }));
    const dialog = within(await screen.findByRole("dialog"));
    await user.type(dialog.getByLabelText("명령 (없으면 이름)"), "x");
    await user.click(dialog.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(within(itemsSection()).getByText(line)).toBeInTheDocument();

    const section = within(itemsSection());
    await user.click(section.getByRole("button", { name: "새 프로그램" }));
    await user.type(section.getByLabelText("이름"), "demo-new");
    server.hold();
    await user.click(section.getByRole("button", { name: "프로그램 등록" }));
    await waitFor(() => expect(server.held()).toBe(true));
    expect(within(itemsSection()).queryByText(line)).not.toBeInTheDocument();
    server.release();
    await waitFor(() => expect(section.queryByLabelText("이름")).not.toBeInTheDocument());
  });

  it("항목을 지우는 요청을 보낼 때 꺼진 수의 줄을 지우고, 취소하면 남긴다", async () => {
    const user = userEvent.setup();
    const line = /^올려도 됨 1개가 꺼졌습니다\./;
    const server = holdReply(
      (method, path) => {
        if (method === "PUT") return { body: { ...ON, update: "notify", opinionsReverted: 1 } };
        if (method === "DELETE" && path.startsWith("/api/items?")) return { status: 204 };
      },
      "DELETE",
      "/api/items?device=demo-mac&kind=program&name=demo-on",
    );
    const { writes } = renderSettings(() => configWith([ON]), server.handle);
    await user.click(screen.getByRole("button", { name: "demo-mac 프로그램 demo-on 수정" }));
    const edit = within(await screen.findByRole("dialog"));
    await user.type(edit.getByLabelText("명령 (없으면 이름)"), "x");
    await user.click(edit.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(within(itemsSection()).getByText(line)).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "demo-mac 프로그램 demo-on 삭제" }));
    const dialog = within(await screen.findByRole("dialog"));
    expect(within(itemsSection()).getByText(line)).toBeInTheDocument();
    await user.click(dialog.getByRole("button", { name: "취소" }));
    expect(within(itemsSection()).getByText(line)).toBeInTheDocument();

    server.hold();
    await user.click(screen.getByRole("button", { name: "demo-mac 프로그램 demo-on 삭제" }));
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "삭제" }),
    );
    await waitFor(() => expect(server.held()).toBe(true));
    expect(within(itemsSection()).queryByText(line)).not.toBeInTheDocument();
    server.release();
    await waitFor(() => expect(writes().some((c) => c.startsWith("DELETE /api/items"))).toBe(true));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    await waitFor(() =>
      expect(within(itemsSection()).getByRole("heading", { name: "등록한 항목" })).toHaveFocus(),
    );
  });
});
