// 이 장비가 아닌 개인 서버의 탭 시험입니다. 탭은 ProgramsPage를 그리고 눌러 엽니다.
// 개인 서버의 구역은 개인 보고서(personal)에 담습니다.
import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import {
  config,
  deployedContainer,
  deployedProject,
  deploySection,
  deviceView,
  finding,
  itemView,
  missingProject,
  program,
  project,
  projectView,
  report,
  serverSection,
  unregisteredDeploy,
  updateLog,
  updateRecord,
} from "../test/fixtures";
import type {
  CommitSource,
  CompareResult,
  ConfigResponse,
  DeviceSection,
  DeviceView,
  Finding,
  ProjectView,
  ReportsResponse,
} from "../types";
import { deployTableOf, type DeployLook } from "../lib/deploy";
import { NO_UPDATES } from "../lib/update";
import { ProgramsPage } from "./ProgramsPage";
import { DIMMED, deployLineText } from "./programParts";

// 본보기의 때(2026-12-12T01:00:13Z)에서 3분 뒤입니다. 시계는 바꾸지 않습니다.
const NOW = new Date("2026-12-12T01:03:13Z");
// [Q1] 개인 서버 탭의 단추 둘이 쓰는 값입니다. 단추를 보는 시험은 actions로 덮어씁니다.
const ACTIONS = {
  refresh: async () => {},
  reportError: () => {},
  checking: false,
  updates: NO_UPDATES,
};

// 서버 탭이 그려지는 장비입니다: 개인 서버, 이 장비가 아님, ssh 별칭이 있음. 떠 있다고 적은 프로젝트가 둘입니다.
const HOME_SSH = deviceView({
  name: "demo-home",
  kind: "server",
  scope: "personal",
  ssh: "demo-home",
  projects: ["demo-blog", "demo-wiki"],
});

// 개인 보고서(personal.json)에 장비 구역과 결과를 담습니다.
function homeReports(sections: DeviceSection[], findings: Finding[] = []): ReportsResponse {
  return {
    personal: report("personal", { devices: sections, findings }),
    local: report("local"),
    errors: [],
  };
}

// 프로그램 화면을 그리고 demo-home 탭을 눌러, 그 탭의 내용(tabpanel)을 돌려줍니다.
async function renderTab(
  reports: ReportsResponse | null,
  cfg: ConfigResponse,
  // [Q1] 개인 서버 탭의 단추 둘이 쓰는 값을 덮어씁니다.
  actions: Partial<{
    refresh: () => Promise<void>;
    reportError: (e: unknown) => void;
    checking: boolean;
  }> = {},
): Promise<HTMLElement> {
  const user = userEvent.setup();
  render(
    <ProgramsPage
      reports={reports}
      config={cfg}
      error={null}
      now={NOW}
      {...ACTIONS}
      {...actions}
    />,
  );
  await user.click(screen.getByRole("tab", { name: /^demo-home/ }));
  return screen.getByRole("tabpanel");
}

// 제목으로 묶음 하나를 찾습니다.
function region(name: string): HTMLElement {
  return screen.getByRole("region", { name });
}

// 이 서버(demo-home)에 떠 있다고 적은 설정의 프로젝트입니다.
function deployedHere(name: string, overrides: Partial<ProjectView> = {}): ProjectView {
  return projectView({
    name,
    deployed: "demo-home",
    remote: `git@example.com:demo/${name}.git`,
    ...overrides,
  });
}

// 떠 있는 것의 결과입니다. id는 deploy.<규칙>:<서버>/<path>, host는 서버, project는 path의 첫 조각입니다.
function deployFinding(
  kind: "mismatch" | "container" | "gone" | "repo-token",
  path: string,
  overrides: Partial<Finding> = {},
  server = "demo-home",
): Finding {
  return finding({
    id: `deploy.${kind}:${server}/${path}`,
    scope: "personal",
    menu: "program",
    category: "deploy",
    host: server,
    project: path.split("/")[0],
    ...overrides,
  });
}

// 지난 결과의 표시를 증거 끝에 붙입니다. Rust의 CARRIED_NOTE와 같은 글입니다.
function carried(f: Finding): Finding {
  return {
    ...f,
    evidence: [...f.evidence, "이번 점검에서 확인하지 못해 지난 결과를 그대로 둡니다"],
  };
}

// 탭 패널 안에서 결과를 그린 배지의 id를 차례대로 모읍니다.
function badgeIds(panel: HTMLElement): (string | null)[] {
  return Array.from(panel.querySelectorAll("[data-finding]"), (el) =>
    el.getAttribute("data-finding"),
  );
}

describe("ServerDeviceTab", () => {
  it.each<[string, DeviceView, DeviceSection, string | null, boolean, "none" | "fresh" | "dimmed"]>(
    [
      [
        "deploy was never asked and two projects are declared",
        HOME_SSH,
        serverSection({ deploy: undefined }),
        '이 서버에 떠 있다고 적은 프로젝트 2개를 아직 읽지 않았습니다. 위의 "지금 점검"을 누르세요.',
        true,
        "none",
      ],
      [
        "deploy was never asked and no project is declared",
        { ...HOME_SSH, projects: [] },
        serverSection({ deploy: undefined }),
        '이 서버에 떠 있는 것을 아직 읽지 않았습니다. 위의 "지금 점검"을 누르세요.',
        true,
        "none",
      ],
      ["deploy was read", HOME_SSH, serverSection(), null, false, "fresh"],
      [
        "deploy was missed with nothing kept",
        HOME_SSH,
        serverSection({ deploy: deploySection({ state: "no-permission", readAt: null }) }),
        "떠 있는 것을 읽지 못했습니다 (3분 전). 그 계정으로는 docker를 쓸 권한이 없습니다. 읽어 둔 결과가 없습니다.",
        true,
        "none",
      ],
      [
        "deploy was missed with a last read",
        HOME_SSH,
        serverSection({ deploy: deploySection({ state: "cut", readAt: "2026-12-10T01:00:13Z" }) }),
        "떠 있는 것을 읽지 못했습니다 (3분 전). 답이 중간에 끊겨 다 읽지 못했습니다. 아래는 2일 전에 읽은 결과입니다.",
        false,
        "dimmed",
      ],
      [
        "the device was not reached with no deploy kept",
        HOME_SSH,
        serverSection({
          state: "unreachable",
          reason: "timeout",
          triedAt: "2026-12-11T22:03:13Z",
          checkedAt: "2026-12-10T01:00:13Z",
          programs: [program({ name: "node" })],
          deploy: undefined,
        }),
        "떠 있는 것은 읽어 둔 결과가 없습니다.",
        true,
        "none",
      ],
      [
        "the device was not reached with a deploy kept",
        HOME_SSH,
        serverSection({
          state: "unreachable",
          reason: "timeout",
          triedAt: "2026-12-11T22:03:13Z",
          checkedAt: "2026-12-10T01:00:13Z",
          programs: [program({ name: "node" })],
          deploy: deploySection({
            triedAt: "2026-12-10T01:00:13Z",
            readAt: "2026-12-10T01:00:13Z",
          }),
        }),
        "아래는 2일 전에 읽은 결과입니다.",
        false,
        "dimmed",
      ],
      [
        "deploy says read without a read time",
        HOME_SSH,
        serverSection({ deploy: deploySection({ state: "read", readAt: null }) }),
        "떠 있는 것을 읽지 못했습니다 (3분 전). 읽지 못한 까닭을 알 수 없습니다. 읽어 둔 결과가 없습니다.",
        true,
        "none",
      ],
    ],
  )("deploy above the first bundle: %s", async (_label, device, section, line, boxed, table) => {
    const panel = await renderTab(homeReports([section]), config({ devices: [device] }));
    // 같은 글이 프로그램 묶음에도 나올 수 있어 첫 묶음 안에서만 찾습니다.
    const deployed = within(panel).getByRole("region", { name: "떠 있는 프로젝트" });
    if (table === "none") {
      expect(within(deployed).queryByRole("table")).not.toBeInTheDocument();
    } else {
      const body = within(deployed).getAllByRole("row").slice(1);
      expect(body.length).toBeGreaterThan(0);
      for (const row of body) expect(row.classList.contains(DIMMED)).toBe(table === "dimmed");
    }
    if (line === null) {
      // 새 값이면 묶음 위에 글이 없고, 읽은 때는 머리 줄이 말합니다.
      expect(within(panel).getByText("3분 전에 읽었습니다.")).toBeInTheDocument();
      expect(
        within(deployed).queryByText(/떠 있는 것|아직 읽지 않았습니다|읽은 결과입니다/),
      ).not.toBeInTheDocument();
      expect(deployed.querySelector(".border-dashed")).toBeNull();
      return;
    }
    // 표가 없는 행은 점선 상자 안의 글, 표가 있는 행은 상자 밖의 글입니다.
    expect(within(deployed).getByText(line).closest(".border-dashed") !== null).toBe(boxed);
  });

  it("has a table exactly when the line above the first bundle is not boxed", () => {
    const cut = deploySection({ state: "cut", readAt: "2026-12-10T01:00:13Z" });
    const denied = deploySection({ state: "no-permission", readAt: null });
    const looks: DeployLook[] = [
      { kind: "not-asked" },
      { kind: "fresh", deploy: deploySection(), readAt: "2026-12-12T01:00:13Z" },
      {
        kind: "missed",
        deploy: cut,
        reason: "답이 중간에 끊겨 다 읽지 못했습니다.",
        last: "2026-12-10T01:00:13Z",
      },
      {
        kind: "missed",
        deploy: denied,
        reason: "그 계정으로는 docker를 쓸 권한이 없습니다.",
        last: null,
      },
      { kind: "kept", deploy: cut, last: "2026-12-10T01:00:13Z" },
      { kind: "kept", deploy: denied, last: null },
      { kind: "kept", deploy: null, last: null },
    ];
    for (const look of looks) {
      const boxed = deployLineText(look, HOME_SSH.projects.length, NOW)?.boxed === true;
      expect(deployTableOf(look) === null).toBe(boxed);
    }
  });

  it("draws the bundles from the last deploy when the device was not reached and has no program rows", async () => {
    const panel = await renderTab(
      homeReports([
        serverSection({
          state: "unreachable",
          reason: "timeout",
          triedAt: "2026-12-11T22:03:13Z",
          checkedAt: null,
          programs: [],
          deploy: deploySection({
            triedAt: "2026-12-10T01:00:13Z",
            readAt: "2026-12-10T01:00:13Z",
          }),
        }),
      ]),
      config({
        devices: [HOME_SSH],
        items: [itemView({ kind: "program", name: "node", device: "demo-home" })],
      }),
    );
    // 프로그램의 지난 줄은 없어도 떠 있는 것의 지난 값이 있으므로 4번(점선 하나)이 아니라 5번입니다.
    expect(
      within(panel).getByText(
        "마지막 점검(3시간 전)에서 demo-home 장비에 닿지 못했습니다. 시간 안에 답이 없었습니다. 아래는 지난 결과입니다.",
      ),
    ).toBeInTheDocument();
    expect(
      within(panel).getByText('터미널에서 "ssh demo-home"이 되는지 확인하세요.'),
    ).toBeInTheDocument();
    expect(
      within(panel).queryByText(
        "demo-home 장비에 닿지 못했습니다 (3시간 전). 시간 안에 답이 없었습니다. 읽어 둔 결과가 없습니다.",
      ),
    ).not.toBeInTheDocument();
    expect(
      within(panel)
        .getAllByRole("region")
        .map((r) => r.getAttribute("aria-label")),
    ).toEqual(["떠 있는 프로젝트", "등록하지 않은 것", "프로그램"]);
    expect(
      within(region("떠 있는 프로젝트")).getByText("아래는 2일 전에 읽은 결과입니다."),
    ).toBeInTheDocument();
    expect(
      within(region("프로그램")).getByText("프로그램은 읽어 둔 결과가 없습니다."),
    ).toBeInTheDocument();
    const unregistered = region("등록하지 않은 것");
    expect(within(unregistered).getByText("2일 전에 읽은 결과입니다.")).toBeInTheDocument();
    const kept = within(unregistered).getAllByRole("row").slice(1);
    expect(kept.length).toBeGreaterThan(0);
    for (const row of kept) {
      expect(row).toHaveClass(DIMMED);
    }
  });

  it("draws every bundle on a server without program items", async () => {
    const panel = await renderTab(homeReports([serverSection()]), config({ devices: [HOME_SSH] }));
    expect(within(panel).getByText("3분 전에 읽었습니다.")).toBeInTheDocument();
    expect(
      within(panel)
        .getAllByRole("region")
        .map((r) => r.getAttribute("aria-label")),
    ).toEqual(["떠 있는 프로젝트", "등록하지 않은 것", "프로그램"]);
    // 등록한 프로그램이 없다는 글은 탭을 끝내지 않고 셋째 묶음 안에 있습니다.
    const programs = within(region("프로그램"));
    expect(programs.getByText("demo-home 장비에 등록한 프로그램이 없습니다")).toBeInTheDocument();
    expect(programs.getByRole("link", { name: "등록 화면으로" })).toHaveAttribute(
      "href",
      "#settings",
    );
  });

  it("draws the read program bundle with its guide lines and row count", async () => {
    const section = serverSection({
      shellPath: "failed",
      programs: [
        program({ name: "node" }),
        program({ name: "demo-cli", status: "unread", problem: "cut", version: null }),
      ],
    });
    await renderTab(
      homeReports([section]),
      config({
        devices: [HOME_SSH],
        items: [
          itemView({ kind: "program", name: "node", device: "demo-home" }),
          itemView({ kind: "program", name: "demo-cli", device: "demo-home" }),
          // 등록만 하고 아직 점검하지 않아 줄이 없는 프로그램입니다.
          itemView({ kind: "program", name: "demo-new", device: "demo-home" }),
        ],
      }),
    );
    const programs = within(region("프로그램"));
    expect(programs.getByText("(2)")).toBeInTheDocument();
    expect(
      programs.getByText(
        "답이 중간에 끊겨 프로그램 1개를 읽지 못했습니다. 지난 값을 그대로 보입니다.",
      ),
    ).toBeInTheDocument();
    expect(
      programs.getByText(
        "demo-home 장비의 셸 시작 파일에서 PATH를 읽지 못했습니다. 이름만 적은 프로그램은 찾지 않았고, 경로를 적은 프로그램만 읽었습니다.",
      ),
    ).toBeInTheDocument();
    expect(
      programs.getByText(
        '등록한 프로그램 1개를 아직 점검하지 않았습니다. 위의 "지금 점검"을 누르세요',
      ),
    ).toBeInTheDocument();
    expect(programs.getAllByRole("row").slice(1)).toHaveLength(2);
  });

  it("the server tab draws the update button in the program group", async () => {
    const user = userEvent.setup();
    const claude = program({
      name: "claude",
      status: "behind",
      version: "2.1.97",
      latest: "2.1.98",
      updatable: { ok: true },
    });
    const outdated = finding({
      id: "program.outdated:demo-home/claude",
      scope: "personal",
      menu: "program",
      project: null,
      host: "demo-home",
    });
    await renderTab(
      homeReports([serverSection({ programs: [claude] })], [outdated]),
      config({
        devices: [HOME_SSH],
        items: [itemView({ name: "claude", device: "demo-home", update: "allow" })],
      }),
    );
    await user.click(within(region("프로그램")).getByRole("button", { name: "claude 올리기" }));
    const dialog = within(screen.getByRole("dialog", { name: "프로그램 올리기" }));
    expect(dialog.getByText("demo-home(서버 · 개인)의 claude를 올립니다.")).toBeInTheDocument();
    expect(
      dialog.getByText("ssh 별칭 demo-home로 들어가 올립니다. 몇 분 걸릴 수 있습니다."),
    ).toBeInTheDocument();
  });

  it("draws no bundle on a server without an ssh alias even with a last section", async () => {
    const home = { ...HOME_SSH, ssh: null };
    const panel = await renderTab(homeReports([serverSection()]), config({ devices: [home] }));
    expect(
      within(panel).getByText(
        "demo-home 장비는 ssh 별칭이 없어 읽지 않습니다. 등록 화면의 장비 수정에서 ssh 별칭을 적으면 다음 점검부터 읽습니다.",
      ),
    ).toBeInTheDocument();
    expect(within(panel).getByRole("link", { name: "등록 화면으로" })).toHaveAttribute(
      "href",
      "#settings",
    );
    expect(
      within(panel).getByText("이 서버에 떠 있다고 적은 프로젝트 2개도 읽지 않습니다."),
    ).toBeInTheDocument();
    expect(within(panel).queryAllByRole("region")).toEqual([]);
    cleanup();

    // 떠 있다고 적은 프로젝트가 없으면 그 줄이 없습니다.
    const bare = await renderTab(
      homeReports([serverSection()]),
      config({ devices: [{ ...home, projects: [] }] }),
    );
    expect(within(bare).getByText(/ssh 별칭이 없어 읽지 않습니다/)).toBeInTheDocument();
    expect(within(bare).queryByText(/떠 있다고 적은/)).not.toBeInTheDocument();
  });

  it("asks for a check without a personal report and for a read without a section", async () => {
    const cfg = config({ devices: [HOME_SSH] });
    const empty = await renderTab({ personal: null, local: report("local"), errors: [] }, cfg);
    expect(
      within(empty).getByText("아직 점검 결과가 없습니다. 지금 점검을 눌러 주세요"),
    ).toBeInTheDocument();
    expect(within(empty).queryAllByRole("region")).toEqual([]);
    cleanup();

    const other = await renderTab(homeReports([serverSection({ name: "demo-nas" })]), cfg);
    expect(
      within(other).getByText('demo-home 장비를 아직 읽지 않았습니다. 위의 "지금 점검"을 누르세요'),
    ).toBeInTheDocument();
    expect(within(other).queryAllByRole("region")).toEqual([]);
  });

  it("says nothing was read from an unreachable server with nothing kept", async () => {
    const cfg = config({ devices: [HOME_SSH] });
    const lost = await renderTab(
      homeReports([
        serverSection({
          state: "unreachable",
          reason: "timeout",
          triedAt: "2026-12-11T22:03:13Z",
          checkedAt: null,
          programs: [],
          deploy: undefined,
        }),
      ]),
      cfg,
    );
    expect(
      within(lost).getByText(
        "demo-home 장비에 닿지 못했습니다 (3시간 전). 시간 안에 답이 없었습니다. 읽어 둔 결과가 없습니다.",
      ),
    ).toBeInTheDocument();
    expect(
      within(lost).getByText('터미널에서 "ssh demo-home"이 되는지 확인하세요.'),
    ).toBeInTheDocument();
    expect(within(lost).queryAllByRole("region")).toEqual([]);
    cleanup();

    // 닿았지만 읽지 못했으면 ssh 글이 없습니다. 떠 있는 것도 다 읽은 적이 없으면 읽어 둔 것이 없습니다.
    const unread = await renderTab(
      homeReports([
        serverSection({
          state: "unread",
          reason: "no-answer",
          triedAt: "2026-12-11T22:03:13Z",
          checkedAt: null,
          programs: [],
          deploy: deploySection({ state: "timeout", readAt: null }),
        }),
      ]),
      cfg,
    );
    expect(
      within(unread).getByText(
        "demo-home 장비에 닿았지만 읽지 못했습니다 (3시간 전). 장비에 닿았지만 점검 답을 끝까지 받지 못했습니다. 읽어 둔 결과가 없습니다.",
      ),
    ).toBeInTheDocument();
    expect(within(unread).queryByText(/터미널에서/)).not.toBeInTheDocument();
    expect(within(unread).queryAllByRole("region")).toEqual([]);
  });

  it("lists report rows first and then the projects only the config places on this server", async () => {
    const twoDaysAgo = "2026-12-10T01:00:13Z";
    const reports = homeReports([
      serverSection({
        deploy: deploySection({
          state: "timeout",
          readAt: twoDaysAgo,
          projects: [deployedProject({ lastSeenAt: twoDaysAgo }), missingProject()],
        }),
      }),
    ]);
    const cfg = config({
      devices: [HOME_SSH],
      projects: [
        // 보고서에 있는 이름은 설정 쪽 줄로 다시 그리지 않습니다.
        deployedHere("demo-blog"),
        deployedHere("demo-api"),
        // 다른 서버에 떠 있다고 적은 것은 이 탭에 없습니다.
        projectView({ name: "demo-shop", deployed: "demo-nas" }),
        deployedHere("demo-photos", { blocked: "demo-reason" }),
      ],
    });
    await renderTab(reports, cfg);
    const group = region("떠 있는 프로젝트");
    expect(within(group).getByText("(4)")).toBeInTheDocument();
    expect(
      within(group)
        .getAllByRole("columnheader")
        .map((h) => h.textContent),
    ).toEqual(["프로젝트", "반영된 커밋", "기준 가지와 견줌", "컨테이너"]);
    const rows = within(group).getAllByRole("row").slice(1);
    const names = ["demo-blog", "demo-wiki", "demo-api", "demo-photos"];
    expect(rows).toHaveLength(names.length);
    names.forEach((name, i) => expect(rows[i]).toHaveAccessibleName(new RegExp(`^${name}\\b`)));
    // 보고서의 줄은 지난 값이라 흐리고, 설정에서 온 줄은 흐리지 않습니다.
    expect(rows[0]).toHaveClass(DIMMED);
    expect(rows[1]).toHaveClass(DIMMED);
    expect(rows[2]).not.toHaveClass(DIMMED);
    expect(rows[3]).not.toHaveClass(DIMMED);
    const pending = within(rows[2]).getByText("아직 읽지 않았습니다. 점검하면 보입니다.");
    const blocked = within(rows[3]).getByText(
      "막힌 프로젝트라 읽지 않습니다. 까닭은 등록 화면에 있습니다.",
    );
    for (const text of [pending, blocked]) {
      const cell = text.closest("td");
      expect(cell).toHaveAttribute("colspan", "3");
      expect(text).toHaveClass("whitespace-normal", "break-keep", "text-muted-foreground");
      expect(cell).not.toHaveClass("whitespace-normal");
    }
  });

  it("writes the four cells of a linked row", async () => {
    const full = "4f2a9c1" + "0".repeat(33);
    const blog = deployedProject({
      commit: { value: full, source: "image-label", partial: false },
      folders: [
        { path: "~/dev/demo-blog", branch: "main" },
        { path: "~/apps/demo-blog", branch: null },
      ],
    });
    const section = serverSection({ deploy: deploySection({ unsorted: 0, projects: [blog] }) });
    // 같은 보고서의 프로젝트 줄입니다. 기준 가지의 커밋이 견준 커밋과 같고 15일 전에 받아 왔습니다.
    const fetched = project({
      name: "demo-blog",
      git: {
        branch: "main",
        head: "a1b2c3d",
        remotes: [],
        lastCommitAt: null,
        from: "remoteBase",
        fetchedAt: "2026-11-27T01:03:13Z",
      },
    });
    const reports = {
      ...homeReports([section]),
      personal: report("personal", { devices: [section], projects: [fetched] }),
    };
    await renderTab(reports, config({ devices: [HOME_SSH] }));
    const row = within(region("떠 있는 프로젝트")).getByRole("row", { name: /^demo-blog\b/ });
    const [name, commit, compare, containers] = within(row).getAllByRole("cell");

    const title = within(name).getByText("demo-blog");
    expect(title).toHaveAttribute("title", "원격 주소로 이음 (이미지의 소스 라벨)");
    expect(title).toHaveClass("block", "max-w-[16rem]", "truncate", "font-medium");
    for (const folder of ["서버 폴더 ~/dev/demo-blog (main)", "서버 폴더 ~/apps/demo-blog"]) {
      expect(within(name).getByText(folder)).toHaveClass("break-all", "max-w-[24rem]");
    }

    expect(within(commit).getByText("4f2a9c1")).toHaveAttribute("title", full);
    expect(commit).toHaveTextContent("4f2a9c1 · 이미지 라벨");

    expect(compare).toHaveTextContent("3커밋 뒤 (main a1b2c3d) · 받아 둔 지 15일");
    expect(within(compare).getByText("받아 둔 지 15일")).toHaveClass("text-sev-medium");

    const box = within(containers).getByText("demo-blog-web-1");
    expect(box).toHaveAttribute("title", "이미지 ghcr.io/demo/demo-blog:latest · 서비스 web");
    expect(box).toHaveClass("inline-block", "max-w-[16rem]", "truncate", "align-bottom");
    expect(containers).toHaveTextContent("도는 중 · 상태 확인 통과");
    const dot = within(containers).getByText("●");
    expect(dot).toHaveAttribute("aria-hidden", "true");
    expect(dot).toHaveClass("text-ok");
    // 이미지 글은 풍선 글로만 보입니다.
    expect(within(row).queryByText(/ghcr\.io/)).not.toBeInTheDocument();
  });

  it("says no project is placed on this server with a link to the settings", async () => {
    const empty = deploySection({ unsorted: 0, withheld: 0, projects: [], unregistered: [] });
    await renderTab(
      homeReports([serverSection({ deploy: empty })]),
      config({ devices: [HOME_SSH] }),
    );
    const group = region("떠 있는 프로젝트");
    expect(within(group).queryByRole("table")).not.toBeInTheDocument();
    // [Q1] 컨테이너가 없다는 줄은 등록하지 않은 것도 없을 때만 씁니다.
    const none = within(group).getByText("이 서버에 떠 있는 컨테이너가 없습니다.");
    const note = within(group).getByText(
      "이 서버에 떠 있다고 적은 프로젝트가 없습니다. 등록 화면의 프로젝트 수정에서 떠 있는 곳을 이 서버로 적으세요.",
    );
    expect(none.compareDocumentPosition(note) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(group).getByRole("link", { name: "등록 화면으로" })).toHaveAttribute(
      "href",
      "#settings",
    );
    // 그린 줄이 없으므로 제목 뒤에 수가 없습니다.
    expect(within(group).queryByText(/^\(\d+\)$/)).not.toBeInTheDocument();
  });

  it("paints the same compare green from an image source and plain from a server folder", async () => {
    const same = (name: string, source: CommitSource, partial: boolean) =>
      deployedProject({
        name,
        commit: { value: "4f2a9c1" + "0".repeat(33), source, partial },
        compare: {
          result: "same",
          reason: null,
          base: "main",
          baseCommit: "a1b2c3d",
          behind: 0,
          ahead: 0,
        },
        containers: [deployedContainer({ name: `${name}-web-1` })],
      });
    const deploy = deploySection({
      unsorted: 0,
      projects: [
        same("demo-api", "image-tag", false),
        same("demo-photos", "server-folder", false),
        same("demo-blog", "image-label", true),
      ],
    });
    await renderTab(homeReports([serverSection({ deploy })]), config({ devices: [HOME_SSH] }));
    const group = region("떠 있는 프로젝트");
    const sameIn = (name: string) =>
      within(within(group).getByRole("row", { name: new RegExp(`^${name}\\b`) })).getByText("같음");
    expect(sameIn("demo-api")).toHaveClass("text-ok");
    expect(sameIn("demo-photos")).not.toHaveClass("text-ok");
    expect(sameIn("demo-blog")).not.toHaveClass("text-ok");
  });

  it("drops the green only on the server with unsorted bundles", async () => {
    const nas = deviceView({
      name: "demo-nas",
      kind: "server",
      scope: "personal",
      ssh: "demo-nas",
    });
    const api = deployedProject({
      name: "demo-api",
      compare: {
        result: "same",
        reason: null,
        base: "main",
        baseCommit: "a1b2c3d",
        behind: 0,
        ahead: 0,
      },
    });
    const reports = homeReports([
      serverSection({ deploy: deploySection({ unsorted: 0, projects: [api], unregistered: [] }) }),
      serverSection({
        name: "demo-nas",
        deploy: deploySection({ unsorted: 1, projects: [api], unregistered: [] }),
      }),
    ]);
    const home = await renderTab(reports, config({ devices: [HOME_SSH, nas] }));
    const homeRow = within(home).getByRole("row", { name: /^demo-api\b/ });
    expect(within(homeRow).getByText("같음")).toHaveClass("text-ok");
    await userEvent.setup().click(screen.getByRole("tab", { name: /^demo-nas/ }));
    const nasRow = within(screen.getByRole("tabpanel")).getByRole("row", { name: /^demo-api\b/ });
    expect(within(nasRow).getByText("같음")).not.toHaveClass("text-ok");
  });

  it("keeps the green rule on a dimmed table with the saved unsorted count", async () => {
    const twoDaysAgo = "2026-12-10T01:00:13Z";
    for (const [unsorted, green] of [
      [0, true],
      [1, false],
    ] as const) {
      const api = deployedProject({
        name: "demo-api",
        lastSeenAt: twoDaysAgo,
        compare: {
          result: "same",
          reason: null,
          base: "main",
          baseCommit: "a1b2c3d",
          behind: 0,
          ahead: 0,
        },
      });
      const deploy = deploySection({
        state: "timeout",
        readAt: twoDaysAgo,
        unsorted,
        projects: [api],
      });
      const panel = await renderTab(
        homeReports([serverSection({ deploy })]),
        config({ devices: [HOME_SSH] }),
      );
      const row = within(panel).getByRole("row", { name: /^demo-api\b/ });
      expect(row).toHaveClass(DIMMED);
      expect(within(row).getByText("같음").classList.contains("text-ok")).toBe(green);
      cleanup();
    }
  });

  it("dims only the deployed bundle when docker alone could not be read", async () => {
    const twoDaysAgo = "2026-12-10T01:00:13Z";
    const reports = homeReports([
      serverSection({
        programs: [program({ name: "node" })],
        deploy: deploySection({
          state: "timeout",
          readAt: twoDaysAgo,
          projects: [deployedProject({ lastSeenAt: twoDaysAgo })],
        }),
      }),
    ]);
    const cfg = config({
      devices: [HOME_SSH],
      items: [itemView({ kind: "program", name: "node", device: "demo-home" })],
    });
    const panel = await renderTab(reports, cfg);
    expect(within(panel).getByText("3분 전에 읽었습니다.")).toBeInTheDocument();
    expect(within(region("프로그램")).getByRole("table")).not.toHaveClass(DIMMED);
    const deployed = within(region("떠 있는 프로젝트")).getAllByRole("row").slice(1);
    expect(deployed.length).toBeGreaterThan(0);
    for (const row of deployed) expect(row).toHaveClass(DIMMED);
    cleanup();
    // 장비를 읽지 못했으면 프로그램 묶음은 지난 줄을 흐린 표로 그립니다.
    await renderTab(
      homeReports([
        serverSection({
          state: "unreachable",
          reason: "timeout",
          triedAt: "2026-12-11T22:03:13Z",
          checkedAt: twoDaysAgo,
          programs: [program({ name: "node" })],
          deploy: deploySection({
            triedAt: twoDaysAgo,
            readAt: twoDaysAgo,
            projects: [deployedProject({ lastSeenAt: twoDaysAgo })],
          }),
        }),
      ]),
      cfg,
    );
    const programs = region("프로그램");
    expect(within(programs).getByText("아래는 2일 전에 읽은 결과입니다.")).toBeInTheDocument();
    expect(within(programs).getByRole("table")).toHaveClass(DIMMED);
    expect(within(programs).getByText("(1)")).toBeInTheDocument();
  });

  it("does not say no containers while a row is not read yet", async () => {
    const empty = deploySection({ unsorted: 0, withheld: 0, projects: [], unregistered: [] });
    await renderTab(
      homeReports([serverSection({ deploy: empty })]),
      config({ devices: [HOME_SSH], projects: [deployedHere("demo-api")] }),
    );
    const group = region("떠 있는 프로젝트");
    const row = within(group).getByRole("row", { name: /^demo-api\b/ });
    expect(within(row).getByText("아직 읽지 않았습니다. 점검하면 보입니다.")).toBeInTheDocument();
    // [Q1] 방금 떠 있는 곳을 적은 프로젝트가 있으면 목록이 비어도 없다고 말하지 않습니다.
    expect(
      within(group).queryByText("이 서버에 떠 있는 컨테이너가 없습니다."),
    ).not.toBeInTheDocument();
  });

  // [Q1] 못 찾은 줄의 뒷문장은 둘째 묶음(등록하지 않은 것)을 가리킵니다.
  it("says not found only when every bundle was sorted", async () => {
    const cases = [
      {
        unsorted: 0,
        lastSeenAt: "2026-12-09T01:03:13Z",
        noRemote: false,
        gone: true,
        text: '이 서버에서 찾지 못했습니다 (마지막으로 본 때: 3일 전). 아래 "등록하지 않은 것"에 있는지 보세요.',
      },
      {
        unsorted: 1,
        lastSeenAt: "2026-12-09T01:03:13Z",
        noRemote: false,
        gone: false,
        text: '서버의 답을 다 읽지 못해 찾지 못했을 수 있습니다 (마지막으로 본 때: 3일 전). 아래 "등록하지 않은 것"에 있는지 보세요.',
      },
      {
        unsorted: 0,
        lastSeenAt: null,
        noRemote: true,
        gone: false,
        text: '원격 주소가 없어 이름으로만 찾습니다. 이 서버에서 찾지 못했습니다. 아래 "등록하지 않은 것"에 있는지 보세요.',
      },
    ];
    for (const { unsorted, lastSeenAt, noRemote, gone, text } of cases) {
      const goneFinding = deployFinding("gone", "demo-wiki", {
        severity: "medium",
        title: "떠 있다고 적은 프로젝트를 서버에서 찾지 못함",
        suggestion: "demo-suggestion",
      });
      const deploy = deploySection({ unsorted, projects: [missingProject({ lastSeenAt })] });
      const panel = await renderTab(
        homeReports([serverSection({ deploy })], gone ? [goneFinding] : []),
        config({ devices: [HOME_SSH], projects: [deployedHere("demo-wiki", { noRemote })] }),
      );
      const row = within(panel).getByRole("row", { name: /^demo-wiki\b/ });
      const cell = within(row).getByText(text).closest("td");
      expect(cell).toHaveAttribute("colspan", "3");
      const badge = within(row).queryByText("찾지 못함");
      if (gone) {
        expect(cell?.firstElementChild).toBe(badge);
        expect(badge).toHaveClass("bg-sev-medium/15");
        expect(badge).toHaveAttribute("title", "demo-suggestion");
        expect(badge).toHaveAttribute("data-finding", goneFinding.id);
      } else {
        expect(badge).not.toBeInTheDocument();
      }
      cleanup();
    }
  });

  it("warns above the table about unsorted bundles even without their rows", async () => {
    const line =
      "어느 프로젝트의 것인지 가르지 못한 묶음이 1개 있습니다. 아래 줄의 답이 그 프로젝트의 전부가 아닐 수 있습니다.";
    // 컨테이너가 하나도 없는 줄만 있어, unsorted가 0이었다면 컨테이너가 없다는 줄이 나왔을 자료입니다.
    const bare = { unsorted: 1, projects: [missingProject()], unregistered: [] };
    const cases = [
      { deploy: deploySection(), shown: true, dimmed: false },
      { deploy: deploySection(bare), shown: true, dimmed: false },
      {
        deploy: deploySection({ ...bare, state: "timeout", readAt: "2026-12-10T01:00:13Z" }),
        shown: true,
        dimmed: true,
      },
      { deploy: deploySection({ unsorted: 0 }), shown: false, dimmed: false },
    ];
    for (const { deploy, shown, dimmed } of cases) {
      await renderTab(homeReports([serverSection({ deploy })]), config({ devices: [HOME_SSH] }));
      const group = region("떠 있는 프로젝트");
      const table = within(group).getByRole("table");
      if (shown) {
        const above = within(group).getByText(line);
        expect(
          above.compareDocumentPosition(table) & Node.DOCUMENT_POSITION_FOLLOWING,
        ).toBeTruthy();
        expect(above.classList.contains(DIMMED)).toBe(dimmed);
      } else {
        expect(within(group).queryByText(line)).not.toBeInTheDocument();
      }
      // [Q1] 컨테이너가 없다는 줄과 함께 나오지 않습니다.
      expect(
        within(group).queryByText("이 서버에 떠 있는 컨테이너가 없습니다."),
      ).not.toBeInTheDocument();
      cleanup();
    }
  });

  it("dims only a kept row that was last seen before the read", async () => {
    const kept = deployedProject({
      name: "demo-api",
      lastSeenAt: "2026-12-10T01:00:13Z",
      containers: [deployedContainer({ name: "demo-api-web-1" })],
    });
    const deploy = deploySection({ projects: [deployedProject(), kept] });
    await renderTab(homeReports([serverSection({ deploy })]), config({ devices: [HOME_SSH] }));
    const group = region("떠 있는 프로젝트");
    const note = "서버의 답을 다 읽지 못해 찾지 못했을 수 있습니다 (마지막으로 본 때: 2일 전)";
    const staleRow = within(group).getByRole("row", { name: /^demo-api\b/ });
    const freshRow = within(group).getByRole("row", { name: /^demo-blog\b/ });
    expect(staleRow).toHaveClass(DIMMED);
    expect(within(staleRow).getByText(note)).toBeInTheDocument();
    expect(freshRow).not.toHaveClass(DIMMED);
    expect(within(freshRow).queryByText(note)).not.toBeInTheDocument();
    expect(within(group).getByRole("table")).not.toHaveClass(DIMMED);
  });

  it("shows every counted deploy finding as a badge in the tab", async () => {
    const findings = [
      deployFinding("mismatch", "demo-blog", {
        severity: "medium",
        title: "떠 있는 것이 기준 가지보다 뒤처짐",
        suggestion: "demo-suggestion",
      }),
      deployFinding("container", "demo-blog/demo-blog-web-1", {
        severity: "urgent",
        title: "컨테이너 demo-blog-web-1: 오류로 멈춤 (종료 코드 137)",
      }),
      deployFinding("gone", "demo-wiki", {
        severity: "medium",
        title: "떠 있다고 적은 프로젝트를 서버에서 찾지 못함",
      }),
      deployFinding("repo-token", "demo-blog", {
        severity: "high",
        title: "서버 폴더의 원격 주소에 인증 정보가 들어 있음",
      }),
    ];
    const deploy = deploySection({ unsorted: 0 });
    const panel = await renderTab(
      homeReports([serverSection({ deploy })], findings),
      config({ devices: [HOME_SSH] }),
    );
    // 탭의 수와 탭 안의 배지 수가 같습니다.
    expect(screen.getByRole("tab", { name: /^demo-home/ })).toHaveTextContent(
      "demo-home4조치 필요 4건",
    );
    const ids = badgeIds(panel);
    expect(ids).toHaveLength(4);
    expect(new Set(ids)).toEqual(new Set(findings.map((f) => f.id)));

    const group = region("떠 있는 프로젝트");
    const blog = within(group).getByRole("row", { name: /^demo-blog\b/ });
    const [name, , compare, containers] = within(blog).getAllByRole("cell");
    const behind = within(compare).getByText("3커밋 뒤");
    expect(behind).toHaveClass("bg-sev-medium/15");
    expect(behind).toHaveAttribute("title", "demo-suggestion");
    expect(within(containers).getByText("도는 중 · 상태 확인 통과")).toHaveClass(
      "bg-sev-urgent/15",
    );
    expect(within(containers).getByText("●")).toHaveClass("text-sev-urgent");
    expect(within(name).getByText("높음")).toHaveClass("bg-sev-high/15");
    expect(
      within(name).getByText("서버 폴더의 원격 주소에 인증 정보가 들어 있음"),
    ).toBeInTheDocument();

    const wiki = within(group).getByRole("row", { name: /^demo-wiki\b/ });
    expect(within(wiki).getByText("찾지 못함")).toHaveClass("bg-sev-medium/15");
  });

  it("lists findings without a row under the table", async () => {
    const old = deployFinding("repo-token", "demo-old", {
      severity: "urgent",
      title: "서버 폴더의 원격 주소에 인증 정보가 들어 있음",
    });
    // 표를 그리는 때와, 읽지 못했고 지난 값도 없어 표가 없는 때입니다.
    const states = [
      { deploy: deploySection(), hasTable: true },
      { deploy: deploySection({ state: "no-permission", readAt: null }), hasTable: false },
    ];
    for (const { deploy, hasTable } of states) {
      const panel = await renderTab(
        homeReports([serverSection({ deploy })], [old]),
        config({ devices: [HOME_SSH] }),
      );
      const group = region("떠 있는 프로젝트");
      const heading = within(group).getByRole("heading", { name: "줄을 찾지 못한 결과" });
      expect(heading.tagName).toBe("H3");
      expect(heading).toHaveClass("mt-3", "text-xs", "font-medium", "text-muted-foreground");
      const line = within(group).getByText(
        "demo-old · 서버 폴더의 원격 주소에 인증 정보가 들어 있음",
      );
      const badge = within(group).getByText("긴급");
      expect(badge).toHaveClass("bg-sev-urgent/15");
      expect(badge).toHaveAttribute("data-finding", old.id);
      expect(
        heading.compareDocumentPosition(badge) & Node.DOCUMENT_POSITION_FOLLOWING,
      ).toBeTruthy();
      expect(badge.compareDocumentPosition(line) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      const table = within(group).queryByRole("table");
      if (hasTable) {
        expect(table).toBeInTheDocument();
        // 표가 있으면 그 아래입니다.
        expect(
          table && table.compareDocumentPosition(heading) & Node.DOCUMENT_POSITION_FOLLOWING,
        ).toBeTruthy();
      } else {
        expect(table).not.toBeInTheDocument();
      }
      expect(badgeIds(panel)).toEqual([old.id]);
      cleanup();
    }
  });

  it("leaves out the findings of another server", async () => {
    const elsewhere = deployFinding(
      "mismatch",
      "demo-blog",
      { title: "떠 있는 것이 기준 가지보다 뒤처짐" },
      "demo-nas",
    );
    const gone = deployFinding("gone", "demo-wiki", {
      title: "떠 있다고 적은 프로젝트를 서버에서 찾지 못함",
    });
    const deploy = deploySection({ unsorted: 0 });
    const panel = await renderTab(
      homeReports([serverSection({ deploy })], [elsewhere, gone]),
      config({ devices: [HOME_SSH] }),
    );
    expect(badgeIds(panel)).toEqual([gone.id]);
    expect(screen.getByRole("tab", { name: /^demo-home/ })).toHaveTextContent(
      "demo-home1조치 필요 1건",
    );
    // 다른 서버의 결과는 줄을 찾지 못한 결과로도 오지 않습니다.
    expect(
      within(panel).queryByRole("heading", { name: "줄을 찾지 못한 결과" }),
    ).not.toBeInTheDocument();
  });

  it("draws the findings of a name only on its first row when the report repeats the name", async () => {
    const token = deployFinding("repo-token", "demo-blog", {
      severity: "high",
      title: "서버 폴더의 원격 주소에 인증 정보가 들어 있음",
    });
    const mismatch = deployFinding("mismatch", "demo-blog", {
      severity: "medium",
      title: "떠 있는 것이 기준 가지보다 뒤처짐",
    });
    const deploy = deploySection({ unsorted: 0, projects: [deployedProject(), deployedProject()] });
    const panel = await renderTab(
      homeReports([serverSection({ deploy })], [token, mismatch]),
      config({ devices: [HOME_SSH] }),
    );
    // 탭의 수와 탭 안의 배지 수가 같습니다.
    expect(screen.getByRole("tab", { name: /^demo-home/ })).toHaveTextContent(
      "demo-home2조치 필요 2건",
    );
    expect(badgeIds(panel)).toEqual([token.id, mismatch.id]);
    expect(within(panel).getAllByText("높음")).toHaveLength(1);
    const [first, second] = within(region("떠 있는 프로젝트")).getAllByRole("row", {
      name: /^demo-blog\b/,
    });
    expect(badgeIds(first)).toEqual([token.id, mismatch.id]);
    expect(badgeIds(second)).toEqual([]);
  });

  it("draws a container finding only on the first line of that name in a row", async () => {
    const down = deployFinding("container", "demo-blog/demo-blog-web-1", {
      severity: "urgent",
      title: "컨테이너 demo-blog-web-1: 오류로 멈춤 (종료 코드 137)",
    });
    const deploy = deploySection({
      unsorted: 0,
      projects: [deployedProject({ containers: [deployedContainer(), deployedContainer()] })],
    });
    const panel = await renderTab(
      homeReports([serverSection({ deploy })], [down]),
      config({ devices: [HOME_SSH] }),
    );
    expect(screen.getByRole("tab", { name: /^demo-home/ })).toHaveTextContent(
      "demo-home1조치 필요 1건",
    );
    expect(badgeIds(panel)).toEqual([down.id]);
    const row = within(region("떠 있는 프로젝트")).getByRole("row", { name: /^demo-blog\b/ });
    const containers = within(row).getAllByRole("cell")[3];
    // 두 줄 모두 글은 그대로이고, 배지는 첫 줄의 것 하나입니다.
    expect(within(containers).getAllByText("도는 중 · 상태 확인 통과")).toHaveLength(2);
    expect(containers.querySelectorAll(".bg-sev-urgent\\/15")).toHaveLength(1);
  });

  it("marks carried deploy findings as last results", async () => {
    const unread = deployedProject({
      compare: {
        result: "not-comparable",
        reason: "not-read",
        base: "main",
        baseCommit: null,
        behind: null,
        ahead: null,
      },
    });
    const deploy = deploySection({ unsorted: 0, projects: [unread, missingProject()] });
    const token = carried(
      deployFinding("repo-token", "demo-blog", {
        severity: "high",
        title: "서버 폴더의 원격 주소에 인증 정보가 들어 있음",
      }),
    );
    const gone = carried(
      deployFinding("gone", "demo-wiki", {
        severity: "medium",
        title: "떠 있다고 적은 프로젝트를 서버에서 찾지 못함",
      }),
    );
    const mismatch = carried(
      deployFinding("mismatch", "demo-blog", {
        severity: "medium",
        title: "떠 있는 것이 기준 가지보다 뒤처짐",
      }),
    );
    const panel = await renderTab(
      homeReports([serverSection({ deploy })], [token, gone, mismatch]),
      config({ devices: [HOME_SSH] }),
    );
    const group = region("떠 있는 프로젝트");
    const blog = within(group).getByRole("row", { name: /^demo-blog\b/ });
    const wiki = within(group).getByRole("row", { name: /^demo-wiki\b/ });

    expect(
      within(blog).getByText("서버 폴더의 원격 주소에 인증 정보가 들어 있음 (지난 결과)"),
    ).toBeInTheDocument();
    expect(within(wiki).getByText("찾지 못함 (지난 결과)")).toHaveAttribute(
      "data-finding",
      gone.id,
    );
    // 견줄 수 없는 줄의 mismatch는 [지난 결과] 줄이고, 겹쳐 적지 않습니다.
    const label = within(blog).getByText("지난 결과");
    expect(label).toHaveClass("bg-sev-medium/15");
    expect(label).toHaveAttribute("data-finding", mismatch.id);
    expect(within(blog).getByText("떠 있는 것이 기준 가지보다 뒤처짐")).toBeInTheDocument();
    expect(within(blog).queryByText(/뒤처짐 \(지난 결과\)/)).not.toBeInTheDocument();

    expect(badgeIds(panel)).toHaveLength(3);
    expect(screen.getByRole("tab", { name: /^demo-home/ })).toHaveTextContent(
      "demo-home3조치 필요 3건",
    );
    cleanup();

    // 견줄 수 있는 줄에서는 앞 낱말의 배지와 컨테이너의 배지 끝에 " (지난 결과)"가 붙습니다.
    const behind = carried(
      deployFinding("mismatch", "demo-blog", {
        severity: "medium",
        title: "떠 있는 것이 기준 가지보다 뒤처짐",
      }),
    );
    const down = carried(
      deployFinding("container", "demo-blog/demo-blog-web-1", {
        severity: "urgent",
        title: "컨테이너 demo-blog-web-1: 오류로 멈춤 (종료 코드 137)",
      }),
    );
    await renderTab(
      homeReports(
        [serverSection({ deploy: deploySection({ unsorted: 0, projects: [deployedProject()] }) })],
        [behind, down],
      ),
      config({ devices: [HOME_SSH] }),
    );
    const linked = within(region("떠 있는 프로젝트")).getByRole("row", { name: /^demo-blog\b/ });
    const [, , compare, containers] = within(linked).getAllByRole("cell");
    expect(within(compare).getByText("3커밋 뒤 (지난 결과)")).toHaveAttribute(
      "data-finding",
      behind.id,
    );
    expect(within(containers).getByText("도는 중 · 상태 확인 통과 (지난 결과)")).toHaveAttribute(
      "data-finding",
      down.id,
    );
  });

  it("lists the other findings of a row under its name in severity order", async () => {
    const findings = [
      deployFinding("repo-token", "demo-blog", {
        severity: "medium",
        title: "서버 폴더의 원격 주소에 인증 정보가 들어 있음",
      }),
      // 화면이 모르는 규칙의 결과도 이름 아래에 둡니다.
      finding({
        id: "deploy.later:demo-home/demo-blog",
        scope: "personal",
        menu: "program",
        category: "deploy",
        host: "demo-home",
        project: "demo-blog",
        severity: "medium",
        title: "demo-later",
      }),
      deployFinding("gone", "demo-blog", {
        severity: "high",
        title: "떠 있다고 적은 프로젝트를 서버에서 찾지 못함",
      }),
      // 줄에 없는 컨테이너의 결과는 그 프로젝트의 이름 아래로 갑니다.
      deployFinding("container", "demo-blog/demo-blog-old-1", {
        severity: "urgent",
        title: "컨테이너 demo-blog-old-1: 오류로 멈춤 (종료 코드 137)",
      }),
    ];
    const deploy = deploySection({ unsorted: 0, projects: [deployedProject()] });
    await renderTab(
      homeReports([serverSection({ deploy })], findings),
      config({ devices: [HOME_SSH] }),
    );
    const row = within(region("떠 있는 프로젝트")).getByRole("row", { name: /^demo-blog\b/ });
    const [name] = within(row).getAllByRole("cell");
    expect(badgeIds(name)).toEqual([
      "deploy.container:demo-home/demo-blog/demo-blog-old-1",
      "deploy.gone:demo-home/demo-blog",
      "deploy.later:demo-home/demo-blog",
      "deploy.repo-token:demo-home/demo-blog",
    ]);
    // 서버 폴더 줄이 결과 줄보다 앞입니다.
    const folder = within(name).getByText("서버 폴더 ~/dev/demo-blog (main)");
    const first = within(name).getByText("긴급");
    expect(folder.compareDocumentPosition(first) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });

  it("shows an unknown text for every catch-all word without green or a same answer", async () => {
    // 떠 있는 것의 state가 받아 주는 낱말이면 읽지 못한 것으로 다루고 둘째 묶음을 그리지 않습니다.
    let tab = await renderTab(
      homeReports([serverSection({ deploy: deploySection({ state: "unknown", readAt: null }) })]),
      config({ devices: [HOME_SSH] }),
    );
    expect(
      within(region("떠 있는 프로젝트")).getByText(
        "떠 있는 것을 읽지 못했습니다 (3분 전). 읽지 못한 까닭을 알 수 없습니다. 읽어 둔 결과가 없습니다.",
      ),
    ).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "등록하지 않은 것" })).not.toBeInTheDocument();
    expect(tab.querySelectorAll(".text-ok")).toHaveLength(0);
    expect(tab.textContent).not.toContain("같음");
    cleanup();

    // 다 읽은 답의 칸마다 받아 주는 낱말과 표에 없는 낱말을 넣습니다.
    const deploy = deploySection({
      projects: [
        deployedProject({
          linkedBy: "other",
          commit: { value: null, source: "unknown", partial: false },
          compare: {
            result: "demo-new" as CompareResult,
            reason: null,
            base: "main",
            baseCommit: "a1b2c3d",
            behind: null,
            ahead: null,
          },
          containers: [deployedContainer({ status: "other", health: "other" })],
        }),
        deployedProject({ name: "demo-api", linkedBy: "source-label", containers: [] }),
      ],
      unregistered: [
        unregisteredDeploy({
          name: "demo-cache",
          repo: null,
          repoHost: null,
          unread: "other",
          containers: [
            deployedContainer({ name: "demo-cache-redis-1", status: "other", health: "other" }),
          ],
        }),
      ],
    });
    tab = await renderTab(
      homeReports([serverSection({ deploy })]),
      config({ devices: [HOME_SSH] }),
    );
    const deployed = region("떠 있는 프로젝트");
    const [name, commit, compare, containers] = within(
      within(deployed).getByRole("row", { name: /^demo-blog/ }),
    ).getAllByRole("cell");
    expect(name).toHaveTextContent("이은 방법을 알 수 없음");
    expect(commit).toHaveTextContent(/^알 수 없음$/);
    expect(compare).toHaveTextContent(/^알 수 없음$/);
    expect(containers).toHaveTextContent("상태: 알 수 없음");
    const api = within(within(deployed).getByRole("row", { name: /^demo-api/ })).getAllByRole(
      "cell",
    );
    expect(api[3]).toHaveTextContent(/^알 수 없음$/);
    const cache = within(
      within(region("등록하지 않은 것")).getByRole("row", { name: /^demo-cache/ }),
    ).getAllByRole("cell");
    expect(cache[1]).toHaveTextContent("상태: 알 수 없음");
    expect(cache[2]).toHaveTextContent("읽지 못한 까닭을 알 수 없습니다");
    expect(cache[3]).toHaveTextContent(/^—$/);
    expect(tab.querySelectorAll(".text-ok")).toHaveLength(0);
    expect(tab.textContent).not.toContain("같음");
  });

  // [Q1] 다 읽은 적이 없으면 둘째 묶음째 없어 "없습니다"를 쓰지 않습니다.
  it("never says nothing is there when nothing was read", async () => {
    const sections = [
      serverSection({ deploy: undefined }),
      serverSection({
        deploy: deploySection({
          state: "no-daemon",
          readAt: null,
          projects: [],
          unregistered: [],
          withheld: 0,
          unsorted: 0,
        }),
      }),
    ];
    for (const section of sections) {
      await renderTab(homeReports([section]), config({ devices: [HOME_SSH] }));
      expect(region("떠 있는 프로젝트")).toBeInTheDocument();
      expect(region("프로그램")).toBeInTheDocument();
      expect(screen.queryByRole("region", { name: "등록하지 않은 것" })).not.toBeInTheDocument();
      expect(screen.queryByText("이 서버에 떠 있는 컨테이너가 없습니다.")).not.toBeInTheDocument();
      expect(screen.queryByText("등록하지 않은 것이 없습니다.")).not.toBeInTheDocument();
      cleanup();
    }
  });

  // [Q1] 둘째 묶음의 "없습니다"와 가린 수, 컨테이너가 없다는 줄이 가리기 전의 목록을 보는지 봅니다.
  it("says nothing is there only with empty lists and no hidden or unsorted bundles", async () => {
    const empty = { projects: [], unregistered: [], withheld: 0, unsorted: 0 };
    const shopHere = deployedHere("demo-shop", { remote: "git@github.com:demo/demo-shop.git" });
    const cases = [
      { deploy: deploySection(empty), projects: [], noContainers: true, nothing: true },
      {
        deploy: deploySection({ ...empty, withheld: 2 }),
        projects: [],
        noContainers: false,
        nothing: false,
      },
      {
        deploy: deploySection({ ...empty, unsorted: 1 }),
        projects: [],
        noContainers: false,
        nothing: false,
      },
      // 보고서의 줄이 모두 가리기에 걸리면 그린 줄이 없으므로 "없습니다"이고, 컨테이너 글은 가리기 전의 목록을 봅니다.
      {
        deploy: deploySection({ ...empty, unregistered: [unregisteredDeploy()] }),
        projects: [shopHere],
        noContainers: false,
        nothing: true,
      },
    ];
    for (const { deploy, projects, noContainers, nothing } of cases) {
      const tab = await renderTab(
        homeReports([serverSection({ deploy })]),
        config({ devices: [HOME_SSH], projects }),
      );
      const group = region("등록하지 않은 것");
      expect(
        within(group).getByText(
          "서버에 떠 있는데 등록한 프로젝트에 이어지지 않은 것입니다. 이름과 상태만 보이고 판정은 하지 않습니다. 등록했지만 떠 있는 곳을 적지 않은 프로젝트의 것도 여기에 보입니다.",
        ),
      ).toBeInTheDocument();
      expect(within(tab).queryByText("이 서버에 떠 있는 컨테이너가 없습니다.") !== null).toBe(
        noContainers,
      );
      expect(within(group).queryByText("등록하지 않은 것이 없습니다.") !== null).toBe(nothing);
      expect(
        within(group).queryByText(
          "회사로 등록했거나 막힌 프로젝트와 이름·저장소·주인이 겹치는 컨테이너와 그 묶음의 컨테이너 2개는 적지 않았습니다.",
        ) !== null,
      ).toBe(deploy.withheld === 2);
      expect(within(group).queryByRole("table")).not.toBeInTheDocument();
      expect(within(group).queryByText(/^\(\d+\)$/)).not.toBeInTheDocument();
      cleanup();
    }
  });

  // [Q1] 지난 값이면 "없습니다"가 지난 때의 글로 바뀝니다.
  it("says what the last read had when the list is old", async () => {
    const deploy = deploySection({
      state: "timeout",
      readAt: "2026-12-10T01:00:13Z",
      projects: [],
      unregistered: [],
      withheld: 0,
      unsorted: 0,
    });
    const tab = await renderTab(
      homeReports([serverSection({ deploy })]),
      config({ devices: [HOME_SSH] }),
    );
    expect(
      within(region("등록하지 않은 것")).getByText(
        "2일 전에 읽었을 때는 등록하지 않은 것이 없었습니다.",
      ),
    ).toBeInTheDocument();
    expect(within(tab).queryByText("등록하지 않은 것이 없습니다.")).not.toBeInTheDocument();
    expect(
      within(tab).queryByText("이 서버에 떠 있는 컨테이너가 없습니다."),
    ).not.toBeInTheDocument();
  });

  it("links only to the registration page whatever the server wrote", async () => {
    const script = "javascript:alert(1)";
    const site = "https://example.com/x";
    const tag = "<a href=x>demo</a>";
    const deploy = deploySection({
      projects: [
        deployedProject({
          name: script,
          folders: [{ path: site, branch: tag }],
          containers: [deployedContainer({ name: site, image: script })],
        }),
      ],
      unregistered: [
        unregisteredDeploy({
          name: tag,
          repo: script,
          repoHost: site,
          containers: [deployedContainer({ name: script, image: site, health: "none" })],
        }),
      ],
    });
    const tab = await renderTab(
      homeReports([serverSection({ deploy })]),
      config({ devices: [HOME_SSH] }),
    );
    // 서버가 보낸 글은 글로만 보입니다.
    expect(region("떠 있는 프로젝트")).toHaveTextContent(script);
    expect(region("떠 있는 프로젝트")).toHaveTextContent(site);
    expect(region("등록하지 않은 것")).toHaveTextContent(tag);
    expect(region("등록하지 않은 것")).toHaveTextContent(`${site}/${script}`);
    const links = within(tab).getAllByRole("link");
    expect(links.length).toBeGreaterThan(0);
    for (const link of links) {
      expect(link).toHaveAttribute("href", "#settings");
    }
    expect(tab.querySelectorAll("[src]")).toHaveLength(0);
  });

  // [Q1] 둘째 묶음의 설명 줄과 줄의 모양입니다.
  it("explains the unregistered bundle", async () => {
    const proxy = unregisteredDeploy({
      name: "demo-proxy",
      compose: false,
      repo: null,
      repoHost: null,
      containers: [
        deployedContainer({
          name: "demo-proxy",
          service: null,
          image: null,
          health: "none",
          commit: null,
        }),
      ],
    });
    const deploy = deploySection({ unregistered: [unregisteredDeploy(), proxy] });
    await renderTab(homeReports([serverSection({ deploy })]), config({ devices: [HOME_SSH] }));
    const group = region("등록하지 않은 것");
    expect(
      within(group).getByText(
        "서버에 떠 있는데 등록한 프로젝트에 이어지지 않은 것입니다. 이름과 상태만 보이고 판정은 하지 않습니다. 등록했지만 떠 있는 곳을 적지 않은 프로젝트의 것도 여기에 보입니다.",
      ),
    ).toBeInTheDocument();
    expect(within(group).getByText("(2)")).toBeInTheDocument();
    expect(
      within(group)
        .getAllByRole("columnheader")
        .map((h) => h.textContent),
    ).toEqual(["이름", "컨테이너", "저장소", "등록"]);
    const shop = within(within(group).getByRole("row", { name: /^demo-shop/ })).getAllByRole(
      "cell",
    );
    expect(shop[0]).toHaveTextContent("compose 묶음 · 1개");
    expect(shop[1]).toHaveTextContent("demo-shop-app-1");
    expect(shop[1]).toHaveTextContent("도는 중");
    expect(shop[1]).toHaveTextContent("ghcr.io/demo/demo-shop:latest");
    expect(shop[2]).toHaveTextContent("github.com/demo/demo-shop");
    const lone = within(within(group).getByRole("row", { name: /^demo-proxy/ })).getAllByRole(
      "cell",
    );
    expect(lone[0]).toHaveTextContent("컨테이너");
    expect(lone[1]).toHaveTextContent("이미지 글을 읽지 못함");
    expect(lone[2]).toHaveTextContent("알 수 없음");
    expect(lone[2]).toHaveTextContent("읽지 못했거나 개인 계정의 저장소가 아닙니다");
    // 새 값이라 줄을 흐리지 않습니다.
    expect(within(group).queryByText("2일 전에 읽은 결과입니다.")).not.toBeInTheDocument();
    for (const row of within(group).getAllByRole("row").slice(1)) {
      expect(row).not.toHaveClass(DIMMED);
    }
  });

  // [Q1] 가린 컨테이너는 수만 적습니다.
  it("counts the withheld containers without naming them", async () => {
    await renderTab(
      homeReports([serverSection({ deploy: deploySection({ withheld: 2 }) })]),
      config({ devices: [HOME_SSH] }),
    );
    const group = region("등록하지 않은 것");
    const intro = within(group).getByText(
      "서버에 떠 있는데 등록한 프로젝트에 이어지지 않은 것입니다. 이름과 상태만 보이고 판정은 하지 않습니다. 등록했지만 떠 있는 곳을 적지 않은 프로젝트의 것도 여기에 보입니다.",
    );
    const withheld = within(group).getByText(
      "회사로 등록했거나 막힌 프로젝트와 이름·저장소·주인이 겹치는 컨테이너와 그 묶음의 컨테이너 2개는 적지 않았습니다.",
    );
    expect(intro.compareDocumentPosition(withheld) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(group).getByRole("table")).toBeInTheDocument();
  });

  // [Q1] 이 서버에 떠 있다고 적은 같은 저장소의 후보는 그리지 않고, 제목의 수는 그린 줄 수입니다.
  it("hides a just registered candidate and counts only drawn rows", async () => {
    const deploy = deploySection({
      unregistered: [
        unregisteredDeploy(),
        unregisteredDeploy({ name: "demo-photos", repo: "demo/demo-photos" }),
        unregisteredDeploy({ name: "demo-cache", repo: null, repoHost: null }),
      ],
    });
    const projects = [
      deployedHere("demo-shop", { remote: "https://github.com/Demo/Demo-Shop.git" }),
      projectView({
        name: "demo-photos",
        deployed: "demo-nas",
        remote: "git@github.com:demo/demo-photos.git",
      }),
    ];
    await renderTab(
      homeReports([serverSection({ deploy })]),
      config({ devices: [HOME_SSH], projects }),
    );
    const group = region("등록하지 않은 것");
    expect(within(group).queryByRole("row", { name: /^demo-shop/ })).not.toBeInTheDocument();
    expect(within(group).getByRole("row", { name: /^demo-photos/ })).toBeInTheDocument();
    expect(within(group).getByRole("row", { name: /^demo-cache/ })).toBeInTheDocument();
    expect(within(group).getByText("(2)")).toBeInTheDocument();
  });

  // [Q1] 위쪽 폴더의 저장소에서 읽은 줄입니다.
  // " (위쪽 폴더의 저장소)"는 Rust a_sub_folder_line_ends_with_the_parent_note와 같은 글입니다.
  it("marks a parent folder repository and names the project of the same repository", async () => {
    const deploy = deploySection({
      unregistered: [
        unregisteredDeploy({
          name: "demo-photos",
          repo: "demo/demo-photos",
          repoFromParent: true,
          repoHost: null,
          sameRepoAs: ["demo-photos"],
        }),
      ],
    });
    const projects = [
      projectView({ name: "demo-photos", remote: "git@github.com:demo/demo-photos.git" }),
    ];
    await renderTab(
      homeReports([serverSection({ deploy })]),
      config({ devices: [HOME_SSH], projects }),
    );
    const row = within(region("등록하지 않은 것")).getByRole("row", { name: /^demo-photos/ });
    const repo = within(row).getAllByRole("cell")[2];
    expect(within(repo).getByText("demo/demo-photos (위쪽 폴더의 저장소)")).toBeInTheDocument();
    expect(
      within(repo).getByText("같은 저장소로 등록한 프로젝트: demo-photos"),
    ).toBeInTheDocument();
    // [Q1] 같은 저장소로 등록한 프로젝트가 꼭 하나라 떠 있는 곳으로 적는 단추가 있습니다.
    expect(
      within(region("등록하지 않은 것")).getByRole("button", {
        name: "demo-photos의 떠 있는 곳을 demo-home으로 적기",
      }),
    ).toHaveTextContent("떠 있는 곳으로 적기");
  });

  // [Q1] 둘째 묶음은 판정하지 않으므로 오류로 멈춘 컨테이너도 등급 색이 없습니다.
  it("paints no severity in the unregistered bundle", async () => {
    const stopped = deployedContainer({
      name: "demo-shop-app-1",
      service: "app",
      image: "ghcr.io/demo/demo-shop:latest",
      status: "exited",
      exitCode: 137,
      health: "none",
      commit: null,
    });
    const deploy = deploySection({ unregistered: [unregisteredDeploy({ containers: [stopped] })] });
    const findings = [
      deployFinding("container", "demo-shop/demo-shop-app-1", { severity: "urgent" }),
    ];
    await renderTab(
      homeReports([serverSection({ deploy })], findings),
      config({ devices: [HOME_SSH] }),
    );
    const group = region("등록하지 않은 것");
    expect(group).toHaveTextContent("오류로 멈춤 (종료 코드 137)");
    expect(group.querySelectorAll("[class*='sev-']")).toHaveLength(0);
    // 이 서버의 결과는 줄을 찾지 못한 결과로 첫 묶음에 보입니다.
    expect(within(region("떠 있는 프로젝트")).getByText("줄을 찾지 못한 결과")).toBeInTheDocument();
  });
});

describe("update log group", () => {
  it("shows the update log as the fourth group", async () => {
    const section = serverSection({ updateLog: updateLog({ records: [updateRecord()] }) });
    const panel = await renderTab(homeReports([section]), config({ devices: [HOME_SSH] }));
    expect(
      within(panel)
        .getAllByRole("region")
        .map((r) => r.getAttribute("aria-label")),
    ).toEqual(["떠 있는 프로젝트", "등록하지 않은 것", "프로그램", "업데이트 기록"]);
    expect(within(region("업데이트 기록")).getByText("claude")).toBeInTheDocument();
  });
});
