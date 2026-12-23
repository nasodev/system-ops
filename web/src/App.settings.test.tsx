import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { StrictMode } from "react";
import { describe, expect, it } from "vitest";
import { App } from "./App";
import { registerGuideText } from "./lib/deployActions";
import { EMPTY_CONFIG, IDLE_STATUS, installFakeServer, type FakeHandler } from "./test/fakeServer";
import {
  deploySection,
  deviceSection,
  deviceView,
  itemView,
  project,
  report,
  unregisteredDeploy,
} from "./test/fixtures";
import type { CheckResponse, ConfigResponse, ReportsResponse, StatusResponse } from "./types";

const STALE_NOTE = "오래된 결과라 다시 점검하는 중…";
const HOUR = 60 * 60 * 1000;

function withToken() {
  sessionStorage.setItem("system-ops-token", "test-token");
}

function ago(ms: number): string {
  return new Date(Date.now() - ms).toISOString();
}

// 개인 프로젝트 하나를 projectAgo 전에, 장비를 deviceAgo 전에 점검한 보고서 한 쌍입니다. null이면 그 보고서가 없습니다.
// 자동 점검은 generatedAt이 아니라 이 점검 시각들 중 가장 오래된 것을 봅니다.
function reportsAged(projectAgo: number | null, deviceAgo: number | null): ReportsResponse {
  return {
    personal:
      projectAgo === null
        ? null
        : report("personal", { projects: [project({ checkedAt: ago(projectAgo) })] }),
    local:
      deviceAgo === null
        ? null
        : report("local", {
            devices: [deviceSection({ triedAt: ago(deviceAgo), checkedAt: ago(deviceAgo) })],
          }),
    errors: [],
  };
}

// 회사 구분의 이 장비가 등록된 설정입니다. 이 장비 구역은 이 장비의 구분(회사: local.json)에서 읽습니다.
const THIS_DEVICE_CONFIG: ConfigResponse = {
  ...EMPTY_CONFIG,
  devices: [deviceView({ name: "demo-mac", kind: "pc", scope: "company", isThis: true })],
  thisDevice: "demo-mac",
};

const ONE_ITEM: ConfigResponse = {
  ...THIS_DEVICE_CONFIG,
  items: [itemView({ name: "demo", command: "demo-tool" })],
};

const CHECK_DONE: CheckResponse = {
  personal: report("personal"),
  local: report("local"),
  warnings: [],
};

type Setup = {
  reports?: ReportsResponse | { status: number; error: string };
  config?: ConfigResponse;
  status?: StatusResponse;
  // POST /api/check 응답 본문을 시험이 정합니다. 미루려면 Promise를 넘깁니다.
  check?: () => CheckResponse | Promise<CheckResponse>;
  extra?: FakeHandler;
};

function serve(options: Setup = {}) {
  const server = installFakeServer((method, path, body) => {
    const extra = options.extra?.(method, path, body);
    if (extra) return extra;
    if (method === "GET" && path === "/api/reports" && options.reports) {
      const r = options.reports;
      return "error" in r ? { status: r.status, body: { error: r.error } } : { body: r };
    }
    if (method === "GET" && path === "/api/config") {
      return { body: options.config ?? THIS_DEVICE_CONFIG };
    }
    if (method === "GET" && path === "/api/status" && options.status) {
      return { body: options.status };
    }
    if (method === "POST" && path === "/api/check") {
      return { body: (options.check ?? (() => CHECK_DONE))() };
    }
  });
  const checkCalls = () => server.calls.filter((c) => c === "POST /api/check");
  return { ...server, checkCalls };
}

// 다음 비동기 일(요청·상태 갱신)이 끝나도록 잠깐 기다립니다.
async function settle() {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, 30));
  });
}

describe("auto check on open", () => {
  it("runs an online check once when the results are older than 24 hours, and says so", async () => {
    withToken();
    let finish: (value: CheckResponse) => void = () => {};
    const server = serve({
      reports: reportsAged(30 * HOUR, 40 * HOUR),
      check: () =>
        new Promise<CheckResponse>((resolve) => {
          finish = resolve;
        }),
    });
    render(<App />);

    expect(await screen.findByText(STALE_NOTE)).toBeInTheDocument();
    await waitFor(() => expect(server.checkCalls()).toHaveLength(1));
    // 본문이 {}이면 서버의 기본값(온라인)으로 점검합니다.
    const post = server.fetchMock.mock.calls.find(([, init]) => init?.method === "POST");
    expect(JSON.parse(post?.[1]?.body as string)).toEqual({});
    expect(screen.getByRole("button", { name: "지금 점검" })).toBeDisabled();

    await act(async () => finish(CHECK_DONE));
    await waitFor(() => expect(screen.queryByText(STALE_NOTE)).not.toBeInTheDocument());
  });

  it("auto_check_runs_once_and_not_when_fresh_or_checking", async () => {
    withToken();
    const user = userEvent.setup();
    // 1) 오래됐으면 한 번만: 다시 불러오고 화면을 옮겨도 다시 부르지 않습니다. (StrictMode도 한 번)
    const stale = serve({ reports: reportsAged(30 * HOUR, null) });
    const first = render(
      <StrictMode>
        <App />
      </StrictMode>,
    );
    await waitFor(() => expect(stale.checkCalls()).toHaveLength(1));
    await waitFor(() => expect(screen.queryByText(STALE_NOTE)).not.toBeInTheDocument());
    await act(async () => {
      history.replaceState(null, "", "/#plugins");
      window.dispatchEvent(new HashChangeEvent("hashchange"));
    });
    await act(async () => {
      history.replaceState(null, "", "/#settings");
      window.dispatchEvent(new HashChangeEvent("hashchange"));
    });
    await settle();
    expect(stale.checkCalls()).toHaveLength(1);
    first.unmount();

    // 2) 프로젝트와 장비를 모두 24시간 안에 점검했으면 부르지 않습니다.
    const fresh = serve({ reports: reportsAged(2 * HOUR, 3 * HOUR) });
    const second = render(<App />);
    await screen.findByRole("heading", { level: 1 });
    await settle();
    expect(fresh.checkCalls()).toHaveLength(0);
    second.unmount();

    // 3) 이미 점검 중이면 부르지 않고, 끝나기를 기다립니다.
    const busy = serve({
      reports: reportsAged(null, null),
      status: { ...IDLE_STATUS, checking: true },
    });
    const third = render(<App />);
    expect(await screen.findByText("점검이 이미 돌고 있습니다")).toBeInTheDocument();
    await settle();
    expect(busy.checkCalls()).toHaveLength(0);
    expect(screen.queryByText(STALE_NOTE)).not.toBeInTheDocument();
    third.unmount();

    // 4) 지금 점검을 직접 눌러도 자동 점검 횟수와 무관하게 사용자의 점검으로 한 번 더 갑니다.
    const manual = serve({ reports: reportsAged(1 * HOUR, 1 * HOUR) });
    render(<App />);
    await user.click(await screen.findByRole("button", { name: "지금 점검" }));
    await waitFor(() => expect(manual.checkCalls()).toHaveLength(1));
  });

  it("checks when both reports are missing even without projects, and not when a load failed", async () => {
    withToken();
    // 프로젝트가 없어도 점검은 이 장비와 플러그인을 봅니다. 이 장비의 시각이 없으니 한 번 부릅니다.
    const noProjects = serve();
    const first = render(<App />);
    await waitFor(() => expect(noProjects.checkCalls()).toHaveLength(1));
    first.unmount();

    // 이 장비가 등록돼 있지 않으면 볼 시각이 없습니다. 프로젝트도 없으면 부르지 않습니다.
    const unmarked = serve({ config: EMPTY_CONFIG });
    const second = render(<App />);
    await screen.findByRole("heading", { level: 1 });
    await settle();
    expect(unmarked.checkCalls()).toHaveLength(0);
    second.unmount();

    // 보고서를 불러오지 못했으면 부르지 않습니다.
    const failed = serve({
      reports: { status: 500, error: "보고서를 읽지 못했습니다" },
    });
    render(<App />);
    expect(await screen.findByText("보고서를 읽지 못했습니다")).toBeInTheDocument();
    await settle();
    expect(failed.checkCalls()).toHaveLength(0);
  });
});

describe("settings page in the app", () => {
  it("opens without reports and refreshes the config after adding an item", async () => {
    withToken();
    history.replaceState(null, "", "/#settings");
    const user = userEvent.setup();
    let added = false;
    const server = serve({
      extra: (method, path) => {
        if (method === "POST" && path === "/api/items") {
          added = true;
          return { status: 201, body: ONE_ITEM.items[0] };
        }
        if (method === "GET" && path === "/api/config") {
          return { body: added ? ONE_ITEM : THIS_DEVICE_CONFIG };
        }
      },
    });
    render(<App />);
    const section = within(await screen.findByRole("region", { name: "등록한 항목" }));
    expect(screen.queryByText(/아직 점검 결과가 없습니다/)).not.toBeInTheDocument();
    expect(section.getByText("등록한 항목이 없습니다")).toBeInTheDocument();
    // 주소로 바로 연 등록 화면에는 안내 띠가 없습니다.
    expect(screen.queryByText(/떠 있는 것을 등록하는 길은 둘입니다/)).not.toBeInTheDocument();

    // 보고서가 없어 화면을 열 때 자동 점검이 한 번 돌고, 끝나면 설정도 다시 읽습니다. 그 뒤부터 셉니다.
    await waitFor(() => expect(server.checkCalls()).toHaveLength(1));
    await settle();
    const configReads = () => server.calls.filter((c) => c === "GET /api/config").length;
    const before = configReads();

    await user.click(section.getByRole("button", { name: "새 프로그램" }));
    await user.type(section.getByLabelText("이름"), "demo");
    await user.type(section.getByLabelText("명령 (없으면 이름)"), "demo-tool");
    await user.click(section.getByRole("button", { name: "프로그램 등록" }));

    expect(await section.findByRole("row", { name: /^— 프로그램 demo\b/ })).toBeInTheDocument();
    expect(configReads()).toBe(before + 1);
  });

  it("reloads the reports and the config after an item delete", async () => {
    withToken();
    history.replaceState(null, "", "/#settings");
    const user = userEvent.setup();
    let deleted = false;
    const server = serve({
      reports: reportsAged(1 * HOUR, 1 * HOUR),
      extra: (method, path) => {
        if (method === "DELETE" && path === "/api/items?kind=program&name=demo") {
          deleted = true;
          return { status: 204 };
        }
        if (method === "GET" && path === "/api/config") {
          return { body: deleted ? EMPTY_CONFIG : ONE_ITEM };
        }
      },
    });
    render(<App />);
    await user.click(await screen.findByRole("button", { name: "프로그램 demo 삭제" }));
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "삭제" }),
    );

    await waitFor(() =>
      expect(screen.queryByRole("button", { name: "프로그램 demo 삭제" })).not.toBeInTheDocument(),
    );
    expect(server.calls.filter((c) => c === "GET /api/reports")).toHaveLength(2);
    expect(server.calls.filter((c) => c === "GET /api/config")).toHaveLength(2);
  });

  it("shows the config error in the banner and stays usable", async () => {
    withToken();
    history.replaceState(null, "", "/#settings");
    serve({
      extra: (method, path) =>
        method === "GET" && path === "/api/config"
          ? { status: 500, body: { error: "설정 파일을 읽지 못했습니다" } }
          : undefined,
    });
    render(<App />);
    expect(await screen.findByRole("alert")).toHaveTextContent("설정 파일을 읽지 못했습니다");
    expect(screen.getByText(/설정을 불러오지 못했습니다/)).toBeInTheDocument();
    expect(screen.queryByText(/아직 점검 결과가 없습니다/)).not.toBeInTheDocument();
  });

  it("puts a failed delete into the top banner", async () => {
    withToken();
    history.replaceState(null, "", "/#settings");
    const user = userEvent.setup();
    serve({
      config: ONE_ITEM,
      extra: (method) =>
        method === "DELETE"
          ? { status: 500, body: { error: "설정을 저장하지 못했습니다" } }
          : undefined,
    });
    render(<App />);
    await user.click(await screen.findByRole("button", { name: "프로그램 demo 삭제" }));
    await user.click(
      within(await screen.findByRole("dialog")).getByRole("button", { name: "삭제" }),
    );
    expect(await screen.findByRole("alert")).toHaveTextContent("설정을 저장하지 못했습니다");
  });

  it("shows the register guide only after the link of an unregistered row", async () => {
    withToken();
    history.replaceState(null, "", "/#programs");
    const user = userEvent.setup();
    // ssh가 있는 개인 서버라야 탭이 등록하지 않은 것을 그립니다.
    const home = deviceView({
      name: "demo-home",
      kind: "server",
      scope: "personal",
      ssh: "demo-home",
    });
    const readAt = ago(1 * HOUR);
    serve({
      config: { ...EMPTY_CONFIG, devices: [home] },
      reports: {
        personal: report("personal", {
          devices: [
            deviceSection({
              name: "demo-home",
              triedAt: readAt,
              checkedAt: readAt,
              deploy: deploySection({
                triedAt: readAt,
                readAt,
                unsorted: 0,
                projects: [],
                unregistered: [unregisteredDeploy({ repoHost: "gitlab.example.com" })],
              }),
            }),
          ],
        }),
        local: report("local"),
        errors: [],
      },
    });
    render(<App />);

    await user.click(await screen.findByRole("tab", { name: "demo-home" }));
    const unregistered = within(screen.getByRole("region", { name: "등록하지 않은 것" }));
    const menu0 = () => within(screen.getByRole("navigation", { name: "메뉴" }));
    await user.click(unregistered.getByRole("link", { name: "등록 화면으로" }));
    const guideText = registerGuideText("demo-home");
    const banner = (await screen.findByText(guideText)).parentElement as HTMLElement;
    expect(banner).toBeInTheDocument();

    // 띠의 닫기를 누르면 띠가 없어집니다. 다시 링크를 따라가면 띠가 다시 뜹니다.
    await user.click(within(banner).getByRole("button", { name: "닫기" }));
    expect(screen.queryByText(guideText)).not.toBeInTheDocument();
    await user.click(menu0().getByRole("link", { name: /프로그램 관리/ }));
    await user.click(await screen.findByRole("tab", { name: "demo-home" }));
    await user.click(
      within(screen.getByRole("region", { name: "등록하지 않은 것" })).getByRole("link", {
        name: "등록 화면으로",
      }),
    );
    expect(await screen.findByText(guideText)).toBeInTheDocument();

    // 메뉴로 프로그램 화면에 갔다가 등록 화면으로 돌아오면 띠가 없습니다.
    const menu = menu0();
    await user.click(menu.getByRole("link", { name: /프로그램 관리/ }));
    await screen.findByRole("tab", { name: "demo-home" });
    await user.click(menu.getByRole("link", { name: /등록/ }));
    await screen.findByRole("region", { name: "등록한 항목" });
    expect(screen.queryByText(/떠 있는 것을 등록하는 길은 둘입니다/)).not.toBeInTheDocument();
  });
});
