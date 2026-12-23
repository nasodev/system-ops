import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { App } from "./App";
import { UPDATING_NOTICE } from "./lib/update";
import { POLL_MS } from "./state/useReports";
import {
  deploySection,
  deviceSection,
  deviceView,
  finding,
  itemView,
  lookup,
  program,
  project,
  projectView,
  report,
  unregisteredDeploy,
} from "./test/fixtures";
import {
  EMPTY_CONFIG,
  EMPTY_REPORTS,
  IDLE_STATUS,
  holdReply,
  installFakeServer,
  type FakeHandler,
  type FakeReply,
} from "./test/fakeServer";
import type { CheckResponse, ReportsResponse, StatusResponse } from "./types";

const TOKEN = "test-token";

function withToken() {
  sessionStorage.setItem("system-ops-token", TOKEN);
}

// 지금으로부터 ms 전의 시각입니다. (헤더의 "N분 전"을 확인할 때 씁니다)
function ago(ms: number): string {
  return new Date(Date.now() - ms).toISOString();
}

// 장비를 방금 점검한 것 말고는 비어 있는 보고서입니다. 결과가 오래되지 않아 화면을 열어도 자동 점검이 돌지 않습니다.
function quietReports(): ReportsResponse {
  return {
    ...EMPTY_REPORTS,
    local: report("local", { devices: [deviceSection({ triedAt: ago(0), checkedAt: ago(0) })] }),
  };
}

const SAMPLE: ReportsResponse = {
  personal: report("personal", {
    generatedAt: ago(5 * 60 * 1000),
    // 머리글의 마지막 점검은 프로젝트를 점검한 시각입니다.
    projects: [project({ checkedAt: ago(5 * 60 * 1000) })],
    findings: [
      finding({ id: "p1", menu: "project", severity: "urgent" }),
      finding({ id: "p2", menu: "project", severity: "medium" }),
      finding({ id: "p3", menu: "project", severity: "low" }),
      finding({ id: "g1", menu: "plugin", severity: "medium", project: null }),
      // 프로젝트가 없는 프로젝트 관리 결과(공개 정보 조회 실패)는 메뉴 개수에 넣지 않습니다.
      finding({
        id: "lookup.failed:kev",
        menu: "project",
        severity: "medium",
        category: "ops",
        project: null,
      }),
    ],
    lookups: [
      lookup({ source: "osv" }),
      lookup({ source: "kev", ok: false, error: "시간 초과" }),
      lookup({ source: "endoflife", cached: true, at: ago(3 * 24 * 60 * 60 * 1000) }),
    ],
  }),
  local: report("local", {
    generatedAt: ago(3 * 60 * 60 * 1000),
    devices: [
      deviceSection({ triedAt: ago(3 * 60 * 60 * 1000), checkedAt: ago(3 * 60 * 60 * 1000) }),
    ],
    projects: [
      project({ name: "corp-demo", scope: "company", checkedAt: ago(3 * 60 * 60 * 1000) }),
    ],
    findings: [finding({ id: "m1", menu: "program", scope: "company", severity: "high" })],
  }),
  errors: [],
};

// [Q1] 서버 탭의 단추를 보는 시험의 가짜 서버입니다. 개인 서버 demo-home의 등록하지 않은 줄 하나가
// 같은 저장소의 프로젝트 demo-photos를 가리킵니다. put은 그 프로젝트의 PUT에 줄 답이고, status는 상태의 답입니다.
function serverTabReplies(put?: FakeReply, status?: StatusResponse): FakeHandler {
  return (method, path) => {
    if (method === "GET" && path === "/api/reports") {
      return {
        body: {
          ...EMPTY_REPORTS,
          personal: report("personal", {
            devices: [
              deviceSection({
                name: "demo-home",
                triedAt: ago(0),
                checkedAt: ago(0),
                deploy: deploySection({
                  unregistered: [unregisteredDeploy({ sameRepoAs: ["demo-photos"] })],
                }),
              }),
            ],
          }),
        },
      };
    }
    if (method === "GET" && path === "/api/config") {
      return {
        body: {
          ...EMPTY_CONFIG,
          devices: [
            deviceView({
              name: "demo-home",
              kind: "server",
              scope: "personal",
              ssh: "demo-home",
            }),
          ],
          projects: [projectView({ name: "demo-photos" })],
        },
      };
    }
    if (method === "PUT" && path === "/api/projects/demo-photos") return put;
    if (method === "GET" && path === "/api/status" && status !== undefined) {
      return { body: status };
    }
  };
}

// 가짜 시계에서 기다리던 일(타이머·Promise)을 모두 끝냅니다.
async function advance(ms: number) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

afterEach(() => {
  vi.useRealTimers();
});

const DONE = { branch: "done", text: "2.1.97 → 2.1.98 올림" };
const DONE_LINE = "2.1.97 → 2.1.98 올림 · 표와 업데이트 기록은 지금 점검 뒤에 바뀝니다";
const RUNNING_LINE =
  "올리는 중입니다. 몇 분 걸릴 수 있습니다. 이 탭을 닫아도 올리기는 계속 돕니다.";

// 이 장비 demo-mac(회사 개발 PC)의 claude가 뒤처졌고 의견이 올려도 됨인 화면입니다. 방금 점검해 자동 점검은 돌지 않습니다.
// demo-mini는 탭을 옮겨 보려고 둔 다른 장비입니다. update는 POST /api/update의 답이고, sent는 받은 몸을 쌓습니다.
function updateReplies(update: FakeReply = { body: DONE }, sent: unknown[] = []): FakeHandler {
  return (method, path, body) => {
    if (method === "GET" && path === "/api/reports") {
      const claude = program({
        name: "claude",
        status: "behind",
        version: "2.1.97",
        latest: "2.1.98",
        updatable: { ok: true },
      });
      const outdated = finding({
        id: "program.outdated:demo-mac/claude",
        scope: "company",
        menu: "program",
        project: null,
        host: "demo-mac",
      });
      return {
        body: {
          ...EMPTY_REPORTS,
          local: report("local", {
            devices: [deviceSection({ triedAt: ago(0), checkedAt: ago(0), programs: [claude] })],
            findings: [outdated],
          }),
        },
      };
    }
    if (method === "GET" && path === "/api/config") {
      return {
        body: {
          ...EMPTY_CONFIG,
          thisDevice: "demo-mac",
          devices: [
            deviceView({ name: "demo-mac", scope: "company", isThis: true }),
            deviceView({ name: "demo-mini", scope: "company", ssh: "demo-mini" }),
          ],
          items: [itemView({ name: "claude", device: "demo-mac", update: "allow" })],
        },
      };
    }
    if (method === "POST" && path === "/api/update") {
      sent.push(body);
      return update;
    }
  };
}

// 줄의 올리기를 누르고 확인 창의 올리기를 누릅니다.
async function pressUpdate(user: ReturnType<typeof userEvent.setup>) {
  await user.click(await screen.findByRole("button", { name: "claude 올리기" }));
  await user.click(within(screen.getByRole("dialog")).getByRole("button", { name: "올리기" }));
}

// 메뉴를 주소로 옮깁니다(같은 탭에서 주소의 # 뒤가 바뀐 것을 흉내 냅니다).
function goTo(hash: string) {
  act(() => {
    history.replaceState(null, "", `/${hash}`);
    window.dispatchEvent(new HashChangeEvent("hashchange"));
  });
}

describe("App", () => {
  it("asks to reopen the terminal address when there is no token", async () => {
    const server = installFakeServer();
    render(<App />);
    expect(
      await screen.findByText("터미널에 나온 화면 주소로 다시 열어 주세요"),
    ).toBeInTheDocument();
    expect(screen.queryByRole("navigation")).not.toBeInTheDocument();
    expect(server.calls).toEqual([]);
  });

  it("shows the same message when the server says 401", async () => {
    withToken();
    installFakeServer(() => ({ status: 401, body: { error: "토큰이 맞지 않습니다" } }));
    render(<App />);
    expect(
      await screen.findByText("터미널에 나온 화면 주소로 다시 열어 주세요"),
    ).toBeInTheDocument();
  });

  it("shows the four menus, projects by default, and the empty state without reports", async () => {
    withToken();
    installFakeServer();
    render(<App />);
    expect(
      await screen.findByText("아직 점검 결과가 없습니다. 지금 점검을 눌러 주세요"),
    ).toBeInTheDocument();

    const nav = screen.getByRole("navigation", { name: "메뉴" });
    const links = within(nav).getAllByRole("link");
    expect(links.map((a) => a.getAttribute("href"))).toEqual([
      "#programs",
      "#plugins",
      "#projects",
      "#settings",
    ]);
    expect(within(nav).getByRole("link", { current: "page" })).toHaveTextContent(
      "3. 프로젝트 관리",
    );
    expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("프로젝트 관리");
    expect(screen.getByText("개인 마지막 점검")).toBeInTheDocument();
  });

  // 프로젝트 화면은 설정의 등록 목록을 받아, 보고서에 줄이 없는 것이 "아직 점검하지 않음"인지 가립니다.
  it("tells the projects page what is registered so it can say a check is needed", async () => {
    withToken();
    installFakeServer((method, path) => {
      if (method === "GET" && path === "/api/reports") return { body: quietReports() };
      if (method === "GET" && path === "/api/config")
        return { body: { ...EMPTY_CONFIG, projects: [projectView()] } };
    });
    render(<App />);
    expect(
      await screen.findByText(
        '등록한 프로젝트 1개를 아직 점검하지 않았습니다. 위의 "지금 점검"을 누르세요',
      ),
    ).toBeInTheDocument();
    expect(screen.queryByText(/등록한 프로젝트가 없습니다/)).not.toBeInTheDocument();
  });

  it("follows the address hash, and the settings page opens without reports", async () => {
    withToken();
    installFakeServer();
    history.replaceState(null, "", "/#settings");
    render(<App />);
    expect(await screen.findByRole("heading", { level: 1 })).toHaveTextContent("등록");
    await screen.findByRole("button", { name: "새 도구" });
    expect(screen.queryByText(/아직 점검 결과가 없습니다/)).not.toBeInTheDocument();

    act(() => {
      history.replaceState(null, "", "/#plugins");
      window.dispatchEvent(new HashChangeEvent("hashchange"));
    });
    expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("플러그인 관리");
  });

  it("puts actionable counts next to the menus and shows last checks and lookups", async () => {
    withToken();
    installFakeServer((_method, path) => (path === "/api/reports" ? { body: SAMPLE } : undefined));
    render(<App />);
    const nav = await screen.findByRole("navigation", { name: "메뉴" });
    await waitFor(() =>
      expect(within(nav).getByRole("link", { name: /3\. 프로젝트 관리/ })).toHaveTextContent(
        "조치 필요 2건",
      ),
    );
    expect(within(nav).getByRole("link", { name: /1\. 프로그램 관리/ })).toHaveTextContent(
      "조치 필요 1건",
    );
    expect(within(nav).getByRole("link", { name: /2\. 플러그인 관리/ })).toHaveTextContent(
      "조치 필요 1건",
    );
    expect(within(nav).getByRole("link", { name: /등록/ })).not.toHaveTextContent("조치");

    const header = screen.getByRole("banner");
    expect(within(header).getByText("5분 전")).toBeInTheDocument();
    expect(within(header).getByText("3시간 전")).toBeInTheDocument();
    expect(within(header).getByText("osv")).toBeInTheDocument();
    expect(within(header).getByText("실패")).toBeInTheDocument();
    // 캐시로 채운 출처는 그 값이 얼마나 오래됐는지 보입니다.
    expect(within(header).getByText("캐시 3일 전")).toBeInTheDocument();
    // 프로젝트 화면은 실제 화면입니다. 개인 탭이 먼저이고 그 프로젝트 줄이 보입니다.
    expect(screen.getByRole("tab", { name: /개인/ })).toHaveAttribute("aria-selected", "true");
    expect(within(screen.getByRole("table")).getByText("api")).toBeInTheDocument();
  });

  it("says the page opens only on this device and gives the programs page the registered devices", async () => {
    withToken();
    history.replaceState(null, "", "/#programs");
    installFakeServer((method, path) => {
      if (method === "GET" && path === "/api/reports") return { body: quietReports() };
      if (method === "GET" && path === "/api/config") {
        return {
          body: {
            ...EMPTY_CONFIG,
            devices: [deviceView({ name: "demo-mac", scope: "company", isThis: true })],
            thisDevice: "demo-mac",
          },
        };
      }
    });
    render(<App />);
    expect(await screen.findByRole("tab", { name: "demo-mac" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(screen.getByText("이 장비에서만 열리는 화면 (localhost)")).toBeInTheDocument();
    expect(screen.queryByText(/맥북에서만/)).not.toBeInTheDocument();
  });

  it("disables 지금 점검 while checking and then lists the warnings", async () => {
    withToken();
    let finish: (value: CheckResponse) => void = () => {};
    const server = installFakeServer((method, path) => {
      if (method === "GET" && path === "/api/reports") return { body: quietReports() };
      if (method === "POST" && path === "/api/check") {
        // 점검 응답을 시험이 정할 때까지 미룹니다.
        return {
          body: new Promise<CheckResponse>((resolve) => {
            finish = resolve;
          }),
        };
      }
    });
    const user = userEvent.setup();
    render(<App />);
    const button = await screen.findByRole("button", { name: "지금 점검" });
    await waitFor(() => expect(server.calls).toHaveLength(3));

    await user.click(button);
    expect(button).toBeDisabled();
    expect(server.calls).toContain("POST /api/check");

    await act(async () => {
      finish({
        personal: report("personal"),
        local: report("local"),
        warnings: ["경고 1", "경고 2"],
      });
    });
    await waitFor(() => expect(button).toBeEnabled());
    expect(screen.getByText("경고 2건")).toBeInTheDocument();
    expect(screen.getByText("경고 1")).toBeInTheDocument();
  });

  it("shows server errors and unreadable report files in banners", async () => {
    withToken();
    installFakeServer((_method, path) => {
      if (path === "/api/reports") {
        return { body: { ...EMPTY_REPORTS, errors: ["personal.json을 읽지 못했습니다"] } };
      }
      if (path === "/api/config")
        return { status: 500, body: { error: "설정 파일을 읽지 못했습니다" } };
    });
    const user = userEvent.setup();
    render(<App />);
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("설정 파일을 읽지 못했습니다");
    expect(screen.getByText("personal.json을 읽지 못했습니다")).toBeInTheDocument();
    // 보고서가 하나도 없어도 불러오기 오류가 있으면 "점검 결과가 없습니다"는 보이지 않습니다.
    expect(screen.queryByText(/아직 점검 결과가 없습니다/)).not.toBeInTheDocument();

    await user.click(within(alert).getByRole("button", { name: "닫기" }));
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  // 멈춘 설정의 글처럼 여러 줄이고 들여 쓴 줄이 있는 서버 오류도 줄바꿈과 앞 공백을 살려 보입니다.
  it("keeps the line breaks of a multi-line server error", async () => {
    withToken();
    const text = "첫 줄입니다.\n   둘째 줄은 공백 셋으로 시작합니다.";
    installFakeServer((_method, path) => {
      // 장비를 방금 점검한 보고서라 자동 점검이 돌지 않습니다.
      if (path === "/api/reports") return { body: quietReports() };
      if (path === "/api/config") return { status: 500, body: { error: text } };
    });
    render(<App />);
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveClass("whitespace-pre-wrap");
    // 닫기 단추의 글도 함께 들어 있어 포함되는지만 봅니다.
    expect(alert.textContent).toContain(text);
  });

  it("sends one automatic check with body {} when nothing is registered but the device result is old", async () => {
    withToken();
    const bodies: unknown[] = [];
    const server = installFakeServer((method, path, body) => {
      if (method === "GET" && path === "/api/config") {
        // 회사 구분의 이 장비가 등록돼 있어, 이 장비 구역은 local.json에서 읽습니다.
        return {
          body: {
            ...EMPTY_CONFIG,
            devices: [deviceView({ name: "demo-mac", scope: "company", isThis: true })],
            thisDevice: "demo-mac",
          },
        };
      }
      if (method === "GET" && path === "/api/reports") {
        // 등록한 프로젝트가 없고, 장비를 30시간 전에 점검했습니다.
        return {
          body: {
            ...EMPTY_REPORTS,
            personal: report("personal"),
            local: report("local", {
              devices: [
                deviceSection({
                  triedAt: ago(30 * 60 * 60 * 1000),
                  checkedAt: ago(30 * 60 * 60 * 1000),
                }),
              ],
            }),
          },
        };
      }
      if (method === "POST" && path === "/api/check") {
        bodies.push(body);
        return { body: { personal: report("personal"), local: report("local"), warnings: [] } };
      }
    });
    render(<App />);
    await waitFor(() => expect(bodies).toHaveLength(1));
    // 보고서를 다시 불러온 뒤에도 더 부르지 않습니다.
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 30));
    });
    expect(server.calls.filter((c) => c === "POST /api/check")).toHaveLength(1);
    expect(bodies).toEqual([{}]);
  });

  it("shows no empty state on any report page when report files failed to read", async () => {
    withToken();
    installFakeServer((_method, path) =>
      path === "/api/reports"
        ? { body: { ...EMPTY_REPORTS, errors: ["local.json을 읽지 못했습니다"] } }
        : undefined,
    );
    for (const hash of ["#programs", "#plugins", "#projects"]) {
      history.replaceState(null, "", `/${hash}`);
      const view = render(<App />);
      await screen.findByText("local.json을 읽지 못했습니다");
      expect(screen.queryByText(/아직 점검 결과가 없습니다/)).not.toBeInTheDocument();
      view.unmount();
    }
  });

  // 보고서 답에 server 키가 없고 상태 답에 그 시각의 키가 없어도 세 화면이 그대로 열립니다.
  it("opens the three report pages when the answers carry no server key and no time for one", async () => {
    withToken();
    history.replaceState(null, "", "/#programs");
    const server = installFakeServer((method, path) => {
      if (method === "GET" && path === "/api/reports") {
        // 방금 점검한 보고서라 자동 점검이 돌지 않습니다.
        return {
          body: {
            personal: report("personal", {
              projects: [project({ name: "demo-api", checkedAt: ago(0) })],
            }),
            local: report("local", {
              devices: [
                deviceSection({
                  triedAt: ago(0),
                  checkedAt: ago(0),
                  programs: [program({ name: "demo-cli" })],
                }),
              ],
            }),
            errors: [],
          },
        };
      }
      if (method === "GET" && path === "/api/status") {
        return { body: { checking: false, updating: false, personalAt: null, localAt: null } };
      }
      if (method === "GET" && path === "/api/config") {
        return {
          body: {
            ...EMPTY_CONFIG,
            devices: [deviceView({ name: "demo-mac", scope: "company", isThis: true })],
            thisDevice: "demo-mac",
          },
        };
      }
    });
    render(<App />);
    expect(await screen.findByRole("tab", { name: "demo-mac" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual(["demo-mac"]);
    expect(within(screen.getByRole("table")).getByText("demo-cli")).toBeInTheDocument();

    act(() => {
      history.replaceState(null, "", "/#projects");
      window.dispatchEvent(new HashChangeEvent("hashchange"));
    });
    expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("프로젝트 관리");
    expect(within(screen.getByRole("table")).getByText("demo-api")).toBeInTheDocument();

    act(() => {
      history.replaceState(null, "", "/#plugins");
      window.dispatchEvent(new HashChangeEvent("hashchange"));
    });
    expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("플러그인 관리");
    expect(screen.getByRole("tab", { name: "demo-mac" })).toHaveAttribute("aria-selected", "true");
    // 받은 것은 세 답뿐입니다. 점검을 부르지도 다시 묻지도 않았습니다.
    expect(server.calls).toEqual(["GET /api/reports", "GET /api/config", "GET /api/status"]);
  });

  // [Q1] 서버 탭의 단추가 App이 넘긴 refresh로 보고서와 설정을 다시 읽습니다.
  it("rereads reports and config after a deployed place is written from the server tab", async () => {
    withToken();
    history.replaceState(null, "", "/#programs");
    const server = installFakeServer(
      serverTabReplies({ body: projectView({ name: "demo-photos", deployed: "demo-home" }) }),
    );
    const user = userEvent.setup();
    render(<App />);
    await user.click(await screen.findByRole("tab", { name: "demo-home" }));
    const before = server.calls.length;

    await user.click(
      screen.getByRole("button", { name: "demo-photos의 떠 있는 곳을 demo-home으로 적기" }),
    );
    await waitFor(() =>
      expect(server.calls.slice(before)).toEqual([
        "PUT /api/projects/demo-photos",
        "GET /api/reports",
        "GET /api/config",
        "GET /api/status",
      ]),
    );
  });

  // [Q1] 서버 탭의 단추가 받은 401은 App이 넘긴 reportError로 토큰 화면이 됩니다.
  it("shows the token screen when writing a deployed place from the server tab gets 401", async () => {
    withToken();
    history.replaceState(null, "", "/#programs");
    installFakeServer(serverTabReplies({ status: 401, body: { error: "토큰이 맞지 않습니다" } }));
    const user = userEvent.setup();
    render(<App />);
    await user.click(await screen.findByRole("tab", { name: "demo-home" }));

    await user.click(
      screen.getByRole("button", { name: "demo-photos의 떠 있는 곳을 demo-home으로 적기" }),
    );
    expect(
      await screen.findByText("터미널에 나온 화면 주소로 다시 열어 주세요"),
    ).toBeInTheDocument();
    expect(screen.queryByRole("tab", { name: "demo-home" })).not.toBeInTheDocument();
  });

  // [Q1] 점검이 도는 동안 서버 탭의 단추는 App이 넘긴 checking으로 꺼집니다.
  it("turns off the server tab button while a check runs", async () => {
    withToken();
    history.replaceState(null, "", "/#programs");
    installFakeServer(serverTabReplies(undefined, { ...IDLE_STATUS, checking: true }));
    const user = userEvent.setup();
    render(<App />);
    await user.click(await screen.findByRole("tab", { name: "demo-home" }));

    const button = screen.getByRole("button", {
      name: "demo-photos의 떠 있는 곳을 demo-home으로 적기",
    });
    expect(button).toBeDisabled();
    expect(button).toHaveAttribute("title", "점검이 끝난 뒤에 누르세요");
  });

  it("the auto check waits for the update to end and is judged once", async () => {
    vi.useFakeTimers();
    withToken();
    let updating = true;
    const server = installFakeServer((method, path) => {
      if (method === "GET" && path === "/api/config") {
        return {
          body: {
            ...EMPTY_CONFIG,
            devices: [deviceView({ name: "demo-mac", scope: "company", isThis: true })],
            thisDevice: "demo-mac",
          },
        };
      }
      if (method === "GET" && path === "/api/reports") {
        // 등록한 프로젝트가 없고, 장비를 30시간 전에 점검했습니다.
        return {
          body: {
            ...EMPTY_REPORTS,
            personal: report("personal"),
            local: report("local", {
              devices: [
                deviceSection({
                  triedAt: ago(30 * 60 * 60 * 1000),
                  checkedAt: ago(30 * 60 * 60 * 1000),
                }),
              ],
            }),
          },
        };
      }
      if (method === "GET" && path === "/api/status") {
        return { body: { ...IDLE_STATUS, updating } };
      }
      if (method === "POST" && path === "/api/check") {
        return { body: { personal: report("personal"), local: report("local"), warnings: [] } };
      }
    });
    const checks = () => server.calls.filter((c) => c === "POST /api/check").length;
    render(<App />);
    await advance(0);
    await advance(POLL_MS);
    expect(screen.getByText(UPDATING_NOTICE)).toBeInTheDocument();
    expect(checks()).toBe(0);

    updating = false;
    await advance(POLL_MS);
    await advance(0);
    expect(checks()).toBe(1);
    await advance(POLL_MS * 3);
    expect(checks()).toBe(1);
  });

  it("the auto check is judged when following the update ends, even if the reload after it fails", async () => {
    vi.useFakeTimers();
    withToken();
    let updating = true;
    let statusAfterEnd = 0;
    const server = installFakeServer((method, path) => {
      if (method === "GET" && path === "/api/config") {
        return {
          body: {
            ...EMPTY_CONFIG,
            devices: [deviceView({ name: "demo-mac", scope: "company", isThis: true })],
            thisDevice: "demo-mac",
          },
        };
      }
      if (method === "GET" && path === "/api/reports") {
        // 등록한 프로젝트가 없고, 장비를 30시간 전에 점검했습니다.
        return {
          body: {
            ...EMPTY_REPORTS,
            personal: report("personal"),
            local: report("local", {
              devices: [
                deviceSection({
                  triedAt: ago(30 * 60 * 60 * 1000),
                  checkedAt: ago(30 * 60 * 60 * 1000),
                }),
              ],
            }),
          },
        };
      }
      if (method === "GET" && path === "/api/status") {
        if (updating) return { body: { ...IDLE_STATUS, updating: true } };
        statusAfterEnd += 1;
        // 끝났다고 답한 물음 다음의 다시 읽기는 상태를 받지 못합니다. 그 뒤의 물음은 다시 받습니다.
        return statusAfterEnd === 2
          ? { status: 500, body: { error: "demo 상태 오류" } }
          : { body: IDLE_STATUS };
      }
      if (method === "POST" && path === "/api/check") {
        return { body: { personal: report("personal"), local: report("local"), warnings: [] } };
      }
    });
    const checks = () => server.calls.filter((c) => c === "POST /api/check").length;
    render(<App />);
    await advance(0);
    await advance(POLL_MS);
    expect(screen.getByText(UPDATING_NOTICE)).toBeInTheDocument();

    updating = false;
    await advance(POLL_MS);
    await advance(0);
    expect(statusAfterEnd).toBe(2);
    expect(screen.getByText("demo 상태 오류")).toBeInTheDocument();
    expect(checks()).toBe(0);

    // 한참 뒤에 화면 주소를 다시 열어 모두 다시 읽어도 점검을 부르지 않습니다.
    await advance(POLL_MS * 3);
    act(() => {
      history.replaceState(null, "", `/#token=${TOKEN}`);
      window.dispatchEvent(new HashChangeEvent("hashchange"));
    });
    await advance(0);
    expect(screen.queryByText("demo 상태 오류")).not.toBeInTheDocument();
    await advance(POLL_MS * 3);
    expect(checks()).toBe(0);
  });

  it("지금 점검 is disabled with the title while an update runs and shows no spinner", async () => {
    withToken();
    history.replaceState(null, "", "/#programs");
    const update = holdReply(updateReplies(), "POST", "/api/update");
    installFakeServer(update.handle);
    const user = userEvent.setup();
    render(<App />);
    update.hold();
    await pressUpdate(user);
    await waitFor(() => expect(update.held()).toBe(true));

    const check = screen.getByRole("button", { name: "지금 점검" });
    expect(check).toBeDisabled();
    expect(check).toHaveAttribute("title", "올리기가 끝난 뒤에 누르세요");
    expect(check).toHaveAttribute("aria-busy", "false");
    expect(check.querySelector(".animate-spin")).toBeNull();

    await act(async () => {
      update.release();
    });
    await waitFor(() => expect(check).toBeEnabled());
    expect(check).not.toHaveAttribute("title");
  });

  it("moving between tabs and menus keeps the running row and its notes", async () => {
    withToken();
    history.replaceState(null, "", "/#programs");
    const update = holdReply(updateReplies(), "POST", "/api/update");
    installFakeServer(update.handle);
    const user = userEvent.setup();
    render(<App />);
    update.hold();
    await pressUpdate(user);
    await waitFor(() => expect(update.held()).toBe(true));
    expect(screen.getByText(RUNNING_LINE)).toBeInTheDocument();

    await user.click(screen.getByRole("tab", { name: "demo-mini" }));
    // 이 장비의 탭 이름 뒤에는 결과의 수가 붙습니다.
    await user.click(screen.getByRole("tab", { name: /^demo-mac/ }));
    expect(screen.getByText(RUNNING_LINE)).toBeInTheDocument();

    goTo("#projects");
    goTo("#programs");
    expect(await screen.findByText(RUNNING_LINE)).toBeInTheDocument();

    await act(async () => {
      update.release();
    });
    expect(await screen.findByText(DONE_LINE)).toBeInTheDocument();

    goTo("#projects");
    goTo("#programs");
    expect(await screen.findByText(DONE_LINE)).toBeInTheDocument();
  });

  it("pressing 올리기 on the page sends the request and shows the result line", async () => {
    withToken();
    history.replaceState(null, "", "/#programs");
    const sent: unknown[] = [];
    const server = installFakeServer(updateReplies(undefined, sent));
    const user = userEvent.setup();
    render(<App />);
    await waitFor(() => expect(server.calls).toHaveLength(3));
    const before = server.calls.length;
    await pressUpdate(user);

    expect(await screen.findByText(DONE_LINE)).toHaveAttribute("role", "status");
    expect(sent).toEqual([{ device: "demo-mac", kind: "program", name: "claude" }]);
    await waitFor(() =>
      expect(server.calls.slice(before)).toEqual([
        "POST /api/update",
        "GET /api/reports",
        "GET /api/config",
        "GET /api/status",
      ]),
    );
    expect(screen.queryByRole("button", { name: "claude 올리기" })).not.toBeInTheDocument();
  });
});
