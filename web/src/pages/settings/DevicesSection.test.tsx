import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { REGISTER_THIS_NOTE } from "../../lib/devices";
import { EMPTY_CONFIG, holdReply } from "../../test/fakeServer";
import { deviceView } from "../../test/fixtures";
import { renderSettings } from "../../test/settingsHarness";
import type { ConfigResponse, DeviceView } from "../../types";

function configWith(devices: DeviceView[]): ConfigResponse {
  const mark = devices.find((d) => d.isThis);
  return { ...EMPTY_CONFIG, devices, thisDevice: mark?.name ?? null };
}

function devicesSection() {
  return screen.getByRole("region", { name: "장비" });
}

const MAC = deviceView({ name: "demo-mac", isThis: true });
const HOME = deviceView({
  name: "demo-home",
  kind: "server",
  scope: "personal",
  projects: ["a", "b"],
});
const LEGACY = deviceView({ name: "demo-legacy", kind: "server", scope: "company" });
const MINI = deviceView({ name: "demo-mini", ssh: "demo-mini" });

describe("DevicesSection", () => {
  it("asks to register this device first when none is marked", async () => {
    const user = userEvent.setup();
    let devices: DeviceView[] = [];
    const { bodies } = renderSettings(
      () => configWith(devices),
      (method, path) => {
        if (method === "POST" && path === "/api/devices") {
          devices = [MAC];
          return { status: 201, body: MAC };
        }
      },
    );
    const section = within(devicesSection());
    expect(section.getByText(REGISTER_THIS_NOTE)).toBeInTheDocument();
    expect(section.getByText("등록한 장비가 없습니다")).toBeInTheDocument();
    // 양식이 열려 있고 "이 장비입니다"가 켜져 있습니다.
    expect(section.getByRole("checkbox", { name: "이 장비입니다" })).toBeChecked();
    expect(section.getByLabelText("종류")).toHaveValue("pc");
    expect(section.getByLabelText("구분")).toHaveValue("company");

    // 이름이 비어 있으면 보내지 않습니다.
    await user.click(section.getByRole("button", { name: "장비 등록" }));
    expect(section.getByText("이름을 입력하세요")).toBeInTheDocument();
    expect(section.getByLabelText("이름")).toHaveFocus();
    expect(bodies()).toEqual([]);

    await user.type(section.getByLabelText("이름"), "demo-mac");
    await user.click(section.getByRole("button", { name: "장비 등록" }));
    await waitFor(() => expect(bodies()).toHaveLength(1));
    expect(bodies()[0]).toEqual({
      call: "POST /api/devices",
      body: { name: "demo-mac", kind: "pc", scope: "company", this: true },
    });

    // 등록하면 안내와 양식이 사라지고 표에 나옵니다.
    expect(await section.findByRole("row", { name: /^demo-mac\b/ })).toBeInTheDocument();
    expect(section.queryByText(REGISTER_THIS_NOTE)).not.toBeInTheDocument();
    expect(section.queryByLabelText("이름")).not.toBeInTheDocument();
  });

  it("lists devices with kind, scope and marks", () => {
    renderSettings(() => configWith([MAC, HOME, LEGACY]));
    const section = within(devicesSection());
    expect(section.getByText("(3)")).toBeInTheDocument();
    expect(section.queryByText(REGISTER_THIS_NOTE)).not.toBeInTheDocument();
    expect(section.queryByLabelText("이름")).not.toBeInTheDocument();

    const mac = within(section.getByRole("row", { name: /^demo-mac\b/ }));
    expect(mac.getByText("개발 PC")).toBeInTheDocument();
    expect(mac.getByText("회사")).toBeInTheDocument();
    expect(mac.getByText("이 장비")).toBeInTheDocument();

    const home = within(section.getByRole("row", { name: /^demo-home\b/ }));
    expect(home.getByText("서버")).toBeInTheDocument();
    expect(home.getByText("개인")).toBeInTheDocument();
    expect(home.getByText("프로젝트 2개")).toBeInTheDocument();
    expect(home.queryByText("이 장비")).not.toBeInTheDocument();

    // 표시가 둘 다인 장비는 둘 다 보입니다.
    expect(section.getAllByRole("columnheader").map((h) => h.textContent)).toEqual([
      "이름",
      "종류",
      "구분",
      "ssh 별칭",
      "표시",
      "수정",
      "삭제",
    ]);
  });

  it("shows both marks on a device that is this one and has projects", () => {
    renderSettings(() =>
      configWith([deviceView({ name: "demo-mac", isThis: true, projects: ["a"] })]),
    );
    const mac = within(within(devicesSection()).getByRole("row", { name: /^demo-mac\b/ }));
    expect(mac.getByText("이 장비")).toBeInTheDocument();
    expect(mac.getByText("프로젝트 1개")).toBeInTheDocument();
  });

  it("keeps the delete button off for this device and for a device with projects", () => {
    renderSettings(() => configWith([MAC, HOME, LEGACY]));
    const mac = screen.getByRole("button", { name: "demo-mac 삭제" });
    expect(mac).toBeDisabled();
    expect(mac).toHaveAttribute("title", "이 장비로 정한 장비는 지울 수 없습니다");
    const home = screen.getByRole("button", { name: "demo-home 삭제" });
    expect(home).toBeDisabled();
    expect(home).toHaveAttribute("title", "프로젝트가 떠 있다고 적은 장비는 지울 수 없습니다");
    const legacy = screen.getByRole("button", { name: "demo-legacy 삭제" });
    expect(legacy).toBeEnabled();
    expect(legacy).not.toHaveAttribute("title");
  });

  it("deletes a free device after the confirmation", async () => {
    const user = userEvent.setup();
    let devices = [MAC, LEGACY];
    const { writes } = renderSettings(
      () => configWith(devices),
      (method, path) => {
        if (method === "DELETE" && path === "/api/devices/demo-legacy") {
          devices = [MAC];
          return { status: 204 };
        }
      },
    );
    await user.click(screen.getByRole("button", { name: "demo-legacy 삭제" }));
    const dialog = within(await screen.findByRole("dialog"));
    expect(dialog.getByText("장비 삭제")).toBeInTheDocument();
    expect(dialog.getByText("demo-legacy 장비를 등록에서 뺍니다.")).toBeInTheDocument();
    expect(writes()).toEqual([]);

    // 취소하면 아무것도 보내지 않습니다.
    await user.click(dialog.getByRole("button", { name: "취소" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(writes()).toEqual([]);

    await user.click(screen.getByRole("button", { name: "demo-legacy 삭제" }));
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "삭제" }),
    );
    await waitFor(() =>
      expect(
        within(devicesSection()).queryByRole("row", { name: /^demo-legacy\b/ }),
      ).not.toBeInTheDocument(),
    );
    expect(writes()).toEqual(["DELETE /api/devices/demo-legacy"]);
    // 지운 줄의 단추가 사라지므로 초점은 구역 제목으로 갑니다.
    expect(within(devicesSection()).getByRole("heading", { name: "장비" })).toHaveFocus();
  });

  it("shows the server's refusal under the form", async () => {
    const user = userEvent.setup();
    const refusal = "같은 이름의 장비가 이미 있습니다";
    const { bodies } = renderSettings(
      () => configWith([MAC]),
      (method, path) =>
        method === "POST" && path === "/api/devices"
          ? { status: 400, body: { error: refusal } }
          : undefined,
    );
    const section = within(devicesSection());
    await user.click(section.getByRole("button", { name: "새 장비" }));
    expect(section.getByRole("checkbox", { name: "이 장비입니다" })).not.toBeChecked();
    await user.type(section.getByLabelText("이름"), "demo-mac");
    await user.selectOptions(section.getByLabelText("종류"), "서버");
    await user.selectOptions(section.getByLabelText("구분"), "개인");
    await user.click(section.getByRole("button", { name: "장비 등록" }));

    const alert = await section.findByRole("alert");
    expect(alert).toHaveTextContent(refusal);
    expect(alert).toHaveFocus();
    // 양식 값은 그대로입니다.
    expect(section.getByLabelText("이름")).toHaveValue("demo-mac");
    expect(section.getByLabelText("종류")).toHaveValue("server");
    expect(section.getByLabelText("구분")).toHaveValue("personal");
    expect(bodies()[0].body).toEqual({ name: "demo-mac", kind: "server", scope: "personal" });
  });

  it("edits a device and sends only what changed", async () => {
    const user = userEvent.setup();
    let devices = [MAC, HOME];
    const { bodies, writes } = renderSettings(
      () => configWith(devices),
      (method, path) => {
        if (method === "PUT" && path === "/api/devices/demo-home") {
          devices = [MAC, { ...HOME, scope: "company" }];
          return { body: devices[1] };
        }
      },
    );
    await user.click(screen.getByRole("button", { name: "demo-home 수정" }));
    const dialog = within(await screen.findByRole("dialog"));
    expect(dialog.getByText("장비 수정")).toBeInTheDocument();
    expect(dialog.getByLabelText("이름")).toHaveValue("demo-home");
    expect(dialog.getByLabelText("종류")).toHaveValue("server");
    expect(dialog.getByLabelText("구분")).toHaveValue("personal");
    expect(dialog.getByRole("checkbox", { name: "이 장비입니다" })).not.toBeChecked();

    await user.selectOptions(dialog.getByLabelText("구분"), "회사");
    await user.click(dialog.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(writes()).toEqual(["PUT /api/devices/demo-home"]);
    expect(bodies()[0].body).toEqual({ scope: "company" });
    expect(
      within(within(devicesSection()).getByRole("row", { name: /^demo-home\b/ })).getByText("회사"),
    ).toBeInTheDocument();
  });

  it("marks another device as this one from the edit dialog", async () => {
    const user = userEvent.setup();
    const { bodies } = renderSettings(
      () => configWith([MAC, LEGACY]),
      (method) => (method === "PUT" ? { body: LEGACY } : undefined),
    );
    await user.click(screen.getByRole("button", { name: "demo-legacy 수정" }));
    const dialog = within(await screen.findByRole("dialog"));
    await user.click(dialog.getByRole("checkbox", { name: "이 장비입니다" }));
    await user.click(dialog.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(bodies()).toHaveLength(1));
    expect(bodies()[0].body).toEqual({ this: true });
  });

  it("keeps the mark on and fixed for the device that is already this one", async () => {
    const user = userEvent.setup();
    const { writes } = renderSettings(() => configWith([MAC]));
    await user.click(screen.getByRole("button", { name: "demo-mac 수정" }));
    const dialog = within(await screen.findByRole("dialog"));
    const mark = dialog.getByRole("checkbox", { name: "이 장비입니다" });
    expect(mark).toBeChecked();
    expect(mark).toBeDisabled();

    // 바뀐 것이 없으면 보내지 않고 닫습니다.
    await user.click(dialog.getByRole("button", { name: "저장" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(writes()).toEqual([]);
  });

  it("checks the name in the edit dialog and shows the server's refusal there", async () => {
    const user = userEvent.setup();
    const refusal = "이 장비는 점검 중이라 고칠 수 없습니다";
    renderSettings(
      () => configWith([MAC, LEGACY]),
      (method) => (method === "PUT" ? { status: 409, body: { error: refusal } } : undefined),
    );
    await user.click(screen.getByRole("button", { name: "demo-legacy 수정" }));
    const dialog = within(await screen.findByRole("dialog"));
    await user.clear(dialog.getByLabelText("이름"));
    await user.click(dialog.getByRole("button", { name: "저장" }));
    expect(dialog.getByText("이름을 입력하세요")).toBeInTheDocument();
    expect(dialog.getByLabelText("이름")).toHaveFocus();

    await user.type(dialog.getByLabelText("이름"), "demo-old");
    await user.click(dialog.getByRole("button", { name: "저장" }));
    expect(await dialog.findByRole("alert")).toHaveTextContent(refusal);
    expect(dialog.getByLabelText("이름")).toHaveValue("demo-old");
  });

  it("sends the ssh alias and turns the field off for this device", async () => {
    const user = userEvent.setup();
    let devices = [MAC];
    const { bodies } = renderSettings(
      () => configWith(devices),
      (method, path) => {
        if (method === "POST" && path === "/api/devices") {
          devices = [MAC, MINI];
          return { status: 201, body: MINI };
        }
      },
    );
    const section = within(devicesSection());
    await user.click(section.getByRole("button", { name: "새 장비" }));
    const ssh = section.getByLabelText("ssh 별칭 (없으면 읽지 않습니다)");
    expect(ssh).toBeEnabled();
    expect(ssh).toHaveValue("");
    expect(ssh).toHaveAccessibleDescription(
      'system-ops를 켠 장비의 ~/.ssh/config에 적은 Host 이름입니다. 터미널에서 "ssh <별칭>"으로 들어갈 수 있어야 합니다.',
    );

    // 이 장비는 ssh 없이 읽으므로, 체크 칸을 켜면 칸이 꺼집니다.
    const mark = section.getByRole("checkbox", { name: "이 장비입니다" });
    await user.click(mark);
    expect(ssh).toBeDisabled();
    expect(ssh).toHaveAccessibleDescription("이 장비는 ssh 없이 바로 읽습니다.");
    await user.click(mark);
    expect(ssh).toBeEnabled();

    await user.type(section.getByLabelText("이름"), "demo-mini");
    await user.type(ssh, " demo-mini ");
    await user.click(section.getByRole("button", { name: "장비 등록" }));
    await waitFor(() => expect(bodies()).toHaveLength(1));
    expect(bodies()[0]).toEqual({
      call: "POST /api/devices",
      body: { name: "demo-mini", kind: "pc", scope: "company", ssh: "demo-mini" },
    });

    // 이미 이 장비인 장비의 대화상자에서도 칸이 꺼져 있습니다.
    await user.click(await screen.findByRole("button", { name: "demo-mac 수정" }));
    const dialog = within(await screen.findByRole("dialog"));
    const locked = dialog.getByLabelText("ssh 별칭 (없으면 읽지 않습니다)");
    expect(locked).toBeDisabled();
    expect(locked).toHaveAccessibleDescription("이 장비는 ssh 없이 바로 읽습니다.");
  });

  it("sends null when the alias is cleared and nothing when it is unchanged", async () => {
    const user = userEvent.setup();
    let devices = [MAC, MINI];
    const { bodies, writes } = renderSettings(
      () => configWith(devices),
      (method, path, body) => {
        if (method === "PUT" && path === "/api/devices/demo-mini") {
          const { ssh } = body as { ssh?: string | null };
          devices = [MAC, { ...MINI, ssh: ssh ?? null }];
          return { body: devices[1] };
        }
      },
    );

    // 끝에 빈칸만 더한 것은 같은 값이라 보내지 않고 닫습니다.
    await user.click(screen.getByRole("button", { name: "demo-mini 수정" }));
    let dialog = within(await screen.findByRole("dialog"));
    const ssh = dialog.getByLabelText("ssh 별칭 (없으면 읽지 않습니다)");
    expect(ssh).toBeEnabled();
    expect(ssh).toHaveValue("demo-mini");
    await user.type(ssh, " ");
    await user.click(dialog.getByRole("button", { name: "저장" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(writes()).toEqual([]);

    // 칸을 비우면 별칭을 지웁니다.
    await user.click(screen.getByRole("button", { name: "demo-mini 수정" }));
    dialog = within(await screen.findByRole("dialog"));
    await user.clear(dialog.getByLabelText("ssh 별칭 (없으면 읽지 않습니다)"));
    await user.click(dialog.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(bodies()).toEqual([{ call: "PUT /api/devices/demo-mini", body: { ssh: null } }]);

    // 지운 뒤에는 칸이 비어 있고, 새로 적은 별칭을 보냅니다.
    await user.click(screen.getByRole("button", { name: "demo-mini 수정" }));
    dialog = within(await screen.findByRole("dialog"));
    const cleared = dialog.getByLabelText("ssh 별칭 (없으면 읽지 않습니다)");
    expect(cleared).toHaveValue("");
    await user.type(cleared, "demo-alias");
    await user.click(dialog.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(bodies()).toHaveLength(2));
    expect(bodies()[1]).toEqual({
      call: "PUT /api/devices/demo-mini",
      body: { ssh: "demo-alias" },
    });
  });

  it("keeps the delete button off for a device with items", () => {
    renderSettings(() =>
      configWith([
        deviceView({ name: "demo-mac", isThis: true, items: 4 }),
        { ...HOME, items: 1 },
        deviceView({ name: "demo-mini", ssh: "demo-mini", items: 2 }),
        LEGACY,
      ]),
    );
    // 까닭은 앞에서부터 처음 맞는 하나만 보입니다.
    expect(screen.getByRole("button", { name: "demo-mac 삭제" })).toHaveAttribute(
      "title",
      "이 장비로 정한 장비는 지울 수 없습니다",
    );
    expect(screen.getByRole("button", { name: "demo-home 삭제" })).toHaveAttribute(
      "title",
      "프로젝트가 떠 있다고 적은 장비는 지울 수 없습니다",
    );
    const mini = screen.getByRole("button", { name: "demo-mini 삭제" });
    expect(mini).toBeDisabled();
    expect(mini).toHaveAttribute("title", "항목을 등록한 장비는 지울 수 없습니다");
    expect(screen.getByRole("button", { name: "demo-legacy 삭제" })).toBeEnabled();
  });

  it("lists the ssh alias and the item count", () => {
    renderSettings(() =>
      configWith([
        deviceView({ name: "demo-mac", isThis: true, items: 2 }),
        deviceView({ name: "demo-mini", ssh: "demo-mini", items: 3, projects: ["a"] }),
        deviceView({ name: "demo-server", kind: "server", scope: "personal" }),
      ]),
    );
    const section = within(devicesSection());
    const cells = (name: RegExp) =>
      within(section.getByRole("row", { name }))
        .getAllByRole("cell")
        .map((c) => c.textContent);
    expect(cells(/^demo-mac\b/).slice(0, 4)).toEqual(["demo-mac", "개발 PC", "🔒회사", "—"]);
    expect(cells(/^demo-mini\b/).slice(0, 4)).toEqual([
      "demo-mini",
      "개발 PC",
      "🔒회사",
      "demo-mini",
    ]);
    expect(cells(/^demo-server\b/).slice(0, 4)).toEqual(["demo-server", "서버", "개인", "—"]);

    const mac = within(section.getByRole("row", { name: /^demo-mac\b/ }));
    expect(mac.getByText("이 장비")).toBeInTheDocument();
    expect(mac.getByText("항목 2개")).toBeInTheDocument();
    const mini = within(section.getByRole("row", { name: /^demo-mini\b/ }));
    expect(mini.getByText("프로젝트 1개")).toBeInTheDocument();
    expect(mini.getByText("항목 3개")).toBeInTheDocument();
    // 항목이 없으면 수를 적지 않습니다.
    const server = within(section.getByRole("row", { name: /^demo-server\b/ }));
    expect(server.queryByText(/^항목 /)).not.toBeInTheDocument();
  });

  it("tells how many 올려도 됨 were turned off after a device edit", async () => {
    const user = userEvent.setup();
    const text =
      "올려도 됨 2개가 꺼졌습니다. 다시 켜려면 터미널에서 system-ops item edit program <이름> --device <장비> --update allow를 치세요.";
    let count = 2;
    const path = "/api/devices/demo-mini";
    const server = holdReply(
      (method, p) =>
        method === "PUT" && p === path ? { body: { ...MINI, opinionsReverted: count } } : undefined,
      "PUT",
      path,
    );
    renderSettings(() => configWith([MAC, MINI]), server.handle);
    // 열 때마다 구분을 개인으로 고쳐 저장한다(설정은 늘 회사라 매번 보낼 것이 있다).
    const save = async () => {
      await user.click(screen.getByRole("button", { name: "demo-mini 수정" }));
      const dialog = within(await screen.findByRole("dialog"));
      await user.selectOptions(dialog.getByLabelText("구분"), "개인");
      await user.click(dialog.getByRole("button", { name: "저장" }));
    };
    await save();
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(within(devicesSection()).getByText(text)).toHaveAttribute("role", "status");
    count = 0;
    server.hold();
    await save();
    await waitFor(() => expect(server.held()).toBe(true));
    // 답이 오기 전, 보내기를 시작한 그때 지운다.
    expect(within(devicesSection()).queryByText(text)).not.toBeInTheDocument();
    server.release();
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
  });

  it("새 장비 양식은 답의 돌린 수를 장비 구역에 알린다", async () => {
    const user = userEvent.setup();
    let count = 1;
    renderSettings(
      () => configWith([MAC]),
      (method, path) =>
        method === "POST" && path === "/api/devices"
          ? { status: 201, body: { ...MINI, opinionsReverted: count } }
          : undefined,
    );
    const register = async (name: string) => {
      const section = within(devicesSection());
      await user.click(section.getByRole("button", { name: "새 장비" }));
      await user.type(section.getByLabelText("이름"), name);
      await user.click(section.getByRole("button", { name: "장비 등록" }));
      await waitFor(() => expect(section.queryByLabelText("이름")).not.toBeInTheDocument());
    };
    await register("demo-mini");
    expect(within(devicesSection()).getByText(/^올려도 됨 1개가 꺼졌습니다\./)).toHaveAttribute(
      "role",
      "status",
    );
    count = 0;
    await register("demo-other");
    expect(
      within(devicesSection()).queryByText(/^올려도 됨 \d+개가 꺼졌습니다/),
    ).not.toBeInTheDocument();
  });

  it("장비를 지우는 요청을 보낼 때 꺼진 수의 줄을 지우고, 취소하면 남긴다", async () => {
    const user = userEvent.setup();
    const line = /^올려도 됨 2개가 꺼졌습니다\./;
    const server = holdReply(
      (method, path) => {
        if (method === "PUT" && path === "/api/devices/demo-mini") {
          return { body: { ...MINI, opinionsReverted: 2 } };
        }
        if (method === "DELETE" && path === "/api/devices/demo-mini") return { status: 204 };
      },
      "DELETE",
      "/api/devices/demo-mini",
    );
    const { writes } = renderSettings(() => configWith([MAC, MINI]), server.handle);
    await user.click(screen.getByRole("button", { name: "demo-mini 수정" }));
    const edit = within(await screen.findByRole("dialog"));
    await user.selectOptions(edit.getByLabelText("구분"), "개인");
    await user.click(edit.getByRole("button", { name: "저장" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(within(devicesSection()).getByText(line)).toBeInTheDocument();

    // 확인이 열려도, 취소해도 줄은 남는다.
    await user.click(screen.getByRole("button", { name: "demo-mini 삭제" }));
    const dialog = within(await screen.findByRole("dialog"));
    expect(within(devicesSection()).getByText(line)).toBeInTheDocument();
    await user.click(dialog.getByRole("button", { name: "취소" }));
    expect(within(devicesSection()).getByText(line)).toBeInTheDocument();

    // 삭제를 확인해 요청을 보내면, 답이 오기 전에 줄이 사라진다.
    server.hold();
    await user.click(screen.getByRole("button", { name: "demo-mini 삭제" }));
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "삭제" }),
    );
    await waitFor(() => expect(server.held()).toBe(true));
    expect(within(devicesSection()).queryByText(line)).not.toBeInTheDocument();
    server.release();
    await waitFor(() => expect(writes()).toContain("DELETE /api/devices/demo-mini"));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    await waitFor(() =>
      expect(within(devicesSection()).getByRole("heading", { name: "장비" })).toHaveFocus(),
    );
  });
});
