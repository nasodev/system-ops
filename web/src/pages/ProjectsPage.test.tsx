import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { NO_REPORTS_MESSAGE } from "../components/EmptyState";
import {
  deployedContainer,
  deployedProject,
  deploySection,
  deviceSection,
  finding,
  lookup,
  missingProject,
  project,
  projectView,
  report,
} from "../test/fixtures";
import type {
  DeployCompare,
  DeviceSection,
  Finding,
  ProjectView,
  ReportsResponse,
  UpgradeVerdict,
} from "../types";
import { DIMMED } from "./programParts";
import { ProjectsPage } from "./ProjectsPage";

const NOW = new Date("2026-11-04T00:00:00Z");

const COMPANY_BANNER = "🔒 회사 프로젝트 · 이 맥에서만 보입니다.";
const PERSONAL_BANNER = "개인 프로젝트 · 결과는 이 맥에 저장됩니다.";

// 개인 프로젝트 api와 회사 프로젝트 billing이 있는 보고서 한 쌍입니다.
function sample(overrides: Partial<ReportsResponse> = {}): ReportsResponse {
  return {
    personal: report("personal", {
      projects: [project({ name: "api" })],
      findings: [
        finding({ id: "a", severity: "low", title: "낮은 문제" }),
        finding({ id: "b", severity: "urgent", title: "급한 문제" }),
        finding({ id: "c", severity: "medium", title: "보통 문제" }),
      ],
      lookups: [lookup({ source: "osv" })],
    }),
    local: report("local", {
      projects: [project({ scope: "company", name: "billing" })],
      findings: [
        finding({
          id: "x",
          scope: "company",
          project: "billing",
          severity: "high",
          title: "회사 문제",
        }),
      ],
      lookups: [lookup({ source: "osv" })],
    }),
    errors: [],
    ...overrides,
  };
}

// registered는 설정에 등록한 프로젝트입니다. 기본은 아무것도 등록하지 않은 것입니다.
function renderPage(
  reports: ReportsResponse | null,
  error: string | null = null,
  registered: ProjectView[] = [],
) {
  return render(<ProjectsPage reports={reports} error={error} now={NOW} registered={registered} />);
}

// 줄이 하나도 없는 보고서 한 쌍입니다. (점검은 했지만 등록한 프로젝트가 없거나 아직 점검하지 않음)
const NO_ROWS: ReportsResponse = {
  personal: report("personal"),
  local: report("local"),
  errors: [],
};

// 폴더 없이 원격만으로 등록한 프로젝트입니다. 이 장비에서 점검하지 않습니다.
function remoteOnly(name: string): ProjectView {
  return { name, scope: "company", remote: `git@example.com:acme/${name}.git`, noRemote: false };
}

const UNCHECKED = (n: number) =>
  `등록한 프로젝트 ${n}개를 아직 점검하지 않았습니다. 위의 "지금 점검"을 누르세요`;

// 표의 데이터 행(머리글 제외)을 이름으로 찾습니다.
function rowOf(name: string): HTMLElement {
  return screen.getByRole("row", { name: new RegExp(name) });
}

// 행의 업그레이드 칸입니다. 넷째 칸입니다. (프로젝트·스택·런타임·업그레이드·보안·서비스)
function upgradeCellOf(name: string): HTMLElement {
  return within(rowOf(name)).getAllByRole("cell")[3];
}

describe("ProjectsPage", () => {
  it("shows the empty state when there are no reports", () => {
    renderPage({ personal: null, local: null, errors: [] });
    expect(screen.getByText(NO_REPORTS_MESSAGE)).toBeInTheDocument();
    expect(screen.queryByRole("tab")).not.toBeInTheDocument();
  });

  it("shows the company strip on the company tab and the personal strip on the personal tab", async () => {
    const user = userEvent.setup();
    renderPage(sample());
    expect(screen.getByText(PERSONAL_BANNER)).toBeInTheDocument();
    expect(screen.queryByText(COMPANY_BANNER)).not.toBeInTheDocument();

    await user.click(screen.getByRole("tab", { name: /회사/ }));
    expect(screen.getByText(COMPANY_BANNER)).toBeInTheDocument();
    expect(screen.queryByText(PERSONAL_BANNER)).not.toBeInTheDocument();
    expect(within(screen.getByRole("table")).getByText("billing")).toBeInTheDocument();
  });

  it("tabs are personal and company, and the company tab keeps its mark", () => {
    renderPage(
      sample({
        local: report("local", {
          projects: [
            project({ scope: "company", name: "x" }),
            project({ scope: "company", name: "y" }),
          ],
        }),
        personal: report("personal", {
          projects: [project({ name: "p1" }), project({ name: "p2" })],
          findings: [
            finding({ id: "1", project: "p1", severity: "high" }),
            finding({ id: "2", project: "p1", severity: "low" }),
          ],
        }),
      }),
    );
    const tabs = screen.getAllByRole("tab");
    expect(tabs.map((t) => t.textContent)).toEqual(["개인1조치 필요 1건", "🔒 회사"]);
    // 조치 필요는 낮음을 빼고 센다
    expect(tabs[0]).toHaveAccessibleName(/조치 필요 1건/);
    expect(tabs[1]).not.toHaveAccessibleName(/조치 필요/);
    // 두 탭 모두 프로젝트 줄을 보고서에 적힌 순서대로 보입니다.
    const names = () =>
      within(screen.getByRole("table"))
        .getAllByRole("button")
        .map((b) => b.textContent);
    expect(names()).toEqual(["p1", "p2"]);
  });

  it("shows only the scopes that have project rows", () => {
    renderPage({
      personal: report("personal", { projects: [project({ name: "api" })] }),
      // 회사 프로젝트가 없어 장비 정보만 들어 있는 local.json입니다.
      local: report("local", {
        devices: [
          deviceSection({ triedAt: "2026-11-03T00:00:00Z", checkedAt: "2026-11-03T00:00:00Z" }),
        ],
      }),
      errors: [],
    });
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual(["개인"]);
    expect(within(screen.getByRole("table")).getByText("api")).toBeInTheDocument();
  });

  it("opens the detail with findings in severity order when a row is clicked", async () => {
    const user = userEvent.setup();
    renderPage(sample());
    await user.click(rowOf("api"));

    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByRole("heading", { name: "api" })).toBeInTheDocument();
    const titles = within(dialog)
      .getAllByRole("listitem")
      .filter((li) => li.hasAttribute("data-finding"))
      .map((li) => li.getAttribute("data-finding"));
    expect(titles).toEqual(["b", "c", "a"]);
    expect(
      within(dialog)
        .getAllByText(/급한 문제|보통 문제|낮은 문제/)
        .map((e) => e.textContent),
    ).toEqual(["급한 문제", "보통 문제", "낮은 문제"]);

    await user.keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("closes the detail with the close button, and shows stack, git and packages", async () => {
    const user = userEvent.setup();
    const reports = sample();
    reports.personal!.projects = [
      project({
        name: "api",
        stack: {
          runtimes: [{ runtime: "node", version: "22.15.0", source: ".nvmrc" }],
          frameworks: [{ name: "next", version: "15.1.0", source: "package.json" }],
          lockfiles: ["package-lock.json"],
        },
        packages: { total: 120, private: 3 },
      }),
    ];
    renderPage(reports);
    await user.click(rowOf("api"));
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText(".nvmrc")).toBeInTheDocument();
    expect(within(dialog).getByText("package.json")).toBeInTheDocument();
    expect(within(dialog).getByText("package-lock.json")).toBeInTheDocument();
    expect(within(dialog).getByText("origin")).toBeInTheDocument();
    expect(within(dialog).getByText("https://example.com/demo/api.git")).toBeInTheDocument();
    expect(within(dialog).getByText("main (폴더 그대로)")).toBeInTheDocument();
    // git 구역은 원격 주소, 읽은 가지, 마지막 커밋 시각만 보입니다. (폴더를 읽었으니 받아 온 때는 없습니다)
    for (const gone of ["업스트림", "올림·받음", "변경", "가지", "받아 온 때"]) {
      expect(within(dialog).queryByText(gone)).not.toBeInTheDocument();
    }
    expect(within(dialog).getByText("읽은 가지")).toBeInTheDocument();
    expect(within(dialog).getByText("마지막 커밋")).toBeInTheDocument();
    expect(within(dialog).getByText("전체 120개 · 비공개 3개")).toBeInTheDocument();

    await user.click(within(dialog).getByRole("button", { name: "닫기" }));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("security_column_shows_the_rust_verdict", () => {
    const reports = sample();
    reports.personal!.projects = [
      project({
        name: "api",
        packages: { total: 10, private: 0 },
        verdict: { upgrade: "none", security: "unverified", unverifiedSources: ["osv"] },
      }),
      project({ name: "empty" }),
    ];
    // 조회 기록이 정상이어도 화면은 Rust의 판정만 봅니다.
    reports.personal!.lookups = [lookup({ source: "osv" })];
    renderPage(reports);
    const badge = within(rowOf("api")).getByText("확인 못 함");
    expect(badge).toHaveAttribute("title", "취약점 조회(osv)를 하지 못해 확인하지 못했습니다");
    expect(within(rowOf("api")).queryByText("없음")).not.toBeInTheDocument();
    expect(within(rowOf("empty")).getByText("없음")).toBeInTheDocument();
  });

  it("shows dashes in the verdict cells for a project without a judgement", () => {
    const reports = sample();
    // 판정하지 않은 프로젝트는 Rust가 기본값(업그레이드 none, 보안 unverified, 이유 없음)을 줍니다.
    reports.personal!.projects = [
      project({
        name: "old",
        packages: { total: 5, private: 0 },
        stack: {
          runtimes: [{ runtime: "node", version: "22", source: ".nvmrc" }],
          frameworks: [],
          lockfiles: [],
        },
        verdict: { upgrade: "none", security: "unverified", unverifiedSources: [] },
      }),
    ];
    renderPage(reports);
    const cells = within(rowOf("old")).getAllByRole("cell");
    // 업그레이드·보안 칸이 모두 —입니다.
    expect(within(cells[3]).getByText("—")).toBeInTheDocument();
    expect(cells[4]).toHaveTextContent(/^—$/);
    expect(within(rowOf("old")).queryByText("확인 못 함")).not.toBeInTheDocument();
    expect(within(rowOf("old")).queryByText("최신")).not.toBeInTheDocument();
  });

  it("counts vuln.package findings with the highest severity, and notes unverifiable ones", () => {
    const reports = sample();
    reports.personal!.projects = [
      project({
        packages: { total: 9, private: 2 },
        verdict: { upgrade: "none", security: "vulns", unverifiedSources: [] },
      }),
    ];
    reports.personal!.findings = [
      finding({ id: "vuln.package:api/npm/aaa@1.0.0", severity: "medium" }),
      finding({ id: "vuln.package:api/npm/bbb@1.0.0", severity: "urgent" }),
      finding({
        id: "vuln.unverifiable:api",
        severity: "low",
        evidence: ["비공개 패키지 2개"],
      }),
    ];
    renderPage(reports);
    const row = rowOf("api");
    expect(within(row).getByText("긴급 · 2건")).toBeInTheDocument();
    expect(within(row).getByText("비공개 2개 확인 불가")).toBeInTheDocument();
    expect(within(row).queryByText("확인 못 함")).not.toBeInTheDocument();
  });

  it("shows the upgrade verdict from the report", () => {
    const reports = sample();
    const judged = (name: string, upgrade: UpgradeVerdict) =>
      project({
        name,
        verdict: { upgrade, security: "none", unverifiedSources: [] },
      });
    reports.personal!.projects = [
      judged("p-eol", "eol"),
      judged("p-new", "new-version"),
      judged("p-patch", "patch"),
      judged("p-latest", "latest"),
      judged("p-none", "none"),
    ];
    // finding이 있어도 칸은 판정을 따릅니다. (finding으로 정하는 규칙은 Rust에 있습니다)
    reports.personal!.findings = [
      finding({ id: "runtime.eol:p-latest/node-18", project: "p-latest" }),
    ];
    renderPage(reports);
    expect(within(rowOf("p-eol")).getByText("지원 종료")).toBeInTheDocument();
    expect(within(rowOf("p-new")).getByText("새 버전 있음")).toBeInTheDocument();
    expect(within(rowOf("p-patch")).getByText("패치 있음")).toBeInTheDocument();
    expect(within(rowOf("p-latest")).getByText("최신")).toBeInTheDocument();
    expect(within(rowOf("p-latest")).queryByText("지원 종료")).not.toBeInTheDocument();
    // 확인할 것이 없으면 회색(neutral) —입니다.
    expect(within(upgradeCellOf("p-none")).getByText("—").className).toMatch(/\bbg-muted\b/);
  });

  it("upgrade_unverified_names_the_version_lookups_it_could_not_do", () => {
    const reports = sample();
    reports.personal!.projects = [
      project({
        name: "p-npm",
        packages: { total: 3, private: 0 },
        verdict: {
          upgrade: "unverified",
          security: "unverified",
          unverifiedSources: ["endoflife", "npm", "osv"],
        },
      }),
    ];
    renderPage(reports);
    const badge = within(upgradeCellOf("p-npm")).getByText("확인 못 함");
    // osv는 취약점 조회라 버전 조회 목록에 넣지 않습니다.
    expect(badge).toHaveAttribute(
      "title",
      "버전 조회(endoflife·npm)를 하지 못해 최신인지 확인하지 못했습니다",
    );
    expect(within(upgradeCellOf("p-npm")).queryByText("최신")).not.toBeInTheDocument();
  });

  it("gives a project that could not be read its own row with its finding", async () => {
    const user = userEvent.setup();
    const reports = sample();
    reports.personal!.projects.push(
      project({
        name: "locked",
        isGit: false,
        git: null,
        skipped: "unreadable",
      }),
    );
    reports.personal!.findings.push(
      finding({
        id: "collect.failed:locked",
        project: "locked",
        severity: "low",
        category: "inventory",
        title: "프로젝트를 읽지 못해 건너뜀",
      }),
    );
    renderPage(reports);
    await user.click(rowOf("locked"));
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText("프로젝트를 읽지 못해 건너뜀")).toBeInTheDocument();
  });

  it("shows the first framework and runtime, and dashes when there are none", () => {
    const reports = sample();
    reports.personal!.projects = [
      project({
        name: "web",
        stack: {
          runtimes: [
            { runtime: "node", version: "22.15.0", source: ".nvmrc" },
            { runtime: "php", version: "8.3.0", source: "composer.json" },
          ],
          frameworks: [
            { name: "next", version: "15.1.0", source: "package.json" },
            { name: "react", version: "19.0.0", source: "package.json" },
          ],
          lockfiles: [],
        },
      }),
      project({ name: "bare" }),
    ];
    renderPage(reports);
    const web = within(rowOf("web"));
    expect(web.getByText("next 15.1.0")).toBeInTheDocument();
    expect(web.getByText("node 22.15.0")).toBeInTheDocument();
    expect(web.queryByText("react 19.0.0")).not.toBeInTheDocument();
    // 스택·런타임·업그레이드 세 칸이 모두 —입니다. (떠 있는 곳을 적지 않아 서비스 칸도 —입니다)
    const cells = within(rowOf("bare")).getAllByRole("cell");
    expect([1, 2, 3, 5].map((i) => cells[i].textContent)).toEqual(["—", "—", "—", "—"]);
  });

  it("long_project_names_truncate_with_title", async () => {
    const longName = "a-very-long-project-name-".repeat(6);
    const reports = sample();
    reports.personal!.projects = [project({ name: longName })];
    renderPage(reports);
    const label = within(screen.getByRole("table")).getByTitle(longName);
    expect(label).toHaveTextContent(longName);
    expect(label.className).toMatch(/\btruncate\b/);
    // 행은 한 줄입니다: 칸 글은 줄바꿈하지 않습니다.
    expect(label.closest("td")?.className).toMatch(/whitespace-nowrap/);
  });

  it("no_empty_state_under_load_error", () => {
    renderPage({ personal: null, local: null, errors: [] }, "보고서를 읽지 못했습니다");
    expect(screen.queryByText(/아직 점검 결과가 없습니다/)).not.toBeInTheDocument();
    expect(screen.queryByRole("tab")).not.toBeInTheDocument();
  });

  it("no_empty_state_when_report_files_failed_to_read", () => {
    renderPage({
      personal: null,
      local: null,
      errors: ["personal.json을 읽지 못했습니다"],
    });
    expect(screen.queryByText(/아직 점검 결과가 없습니다/)).not.toBeInTheDocument();
  });

  it("with nothing registered it points to the registration screen", async () => {
    const user = userEvent.setup();
    renderPage({ personal: report("personal"), local: report("local"), errors: [] });
    expect(
      screen.getByText(/^등록한 프로젝트가 없습니다\. .*에서 프로젝트를 더하세요$/),
    ).toBeInTheDocument();
    expect(screen.queryByRole("tab")).not.toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();

    const link = screen.getByRole("link", { name: "등록 화면" });
    expect(link).toHaveAttribute("href", "#settings");
    // 누르면 주소의 해시가 settings로 바뀌어 등록 화면이 열립니다.
    await user.click(link);
    expect(location.hash).toBe("#settings");
  });

  it("with projects registered but no rows it says they are not checked yet", () => {
    renderPage(NO_ROWS, null, [
      projectView({ name: "demo-blog" }),
      projectView({ name: "demo-api", scope: "company", path: "~/work/demo-api" }),
      projectView({
        name: "demo-old",
        path: "~/code/demo-old",
        blocked: "원격 주소의 주인(acme)이 개인 계정 목록에 없습니다",
      }),
      remoteOnly("demo-remote"),
    ]);
    // 폴더가 있고 막히지 않은 두 개만 셉니다.
    expect(screen.getByText(UNCHECKED(2))).toBeInTheDocument();
    expect(screen.queryByText(/등록한 프로젝트가 없습니다/)).not.toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "등록 화면" })).not.toBeInTheDocument();
    expect(screen.queryByRole("tab")).not.toBeInTheDocument();
  });

  it("with only blocked or folderless projects registered it says none can be checked here", () => {
    renderPage(NO_ROWS, null, [
      projectView({
        name: "demo-old",
        blocked: "원격 주소의 주인(acme)이 개인 계정 목록에 없습니다",
      }),
      remoteOnly("demo-remote"),
    ]);
    expect(
      screen.getByText("등록한 프로젝트 가운데 이 장비에서 점검할 수 있는 것이 없습니다"),
    ).toBeInTheDocument();
    expect(screen.queryByText(/아직 점검하지 않았습니다/)).not.toBeInTheDocument();
    expect(screen.queryByText(/등록한 프로젝트가 없습니다/)).not.toBeInTheDocument();
  });

  it("names the registered projects without a row in one line above the tabs", () => {
    const rows = [
      projectView({ name: "api" }),
      projectView({ name: "billing", scope: "company", path: "~/work/billing" }),
    ];
    const { unmount } = renderPage(sample(), null, [
      ...rows,
      projectView({ name: "demo-new", path: "~/code/demo-new" }),
      projectView({ name: "demo-next", scope: "company", path: "~/work/demo-next" }),
      projectView({
        name: "demo-old",
        blocked: "원격 주소의 주인(acme)이 개인 계정 목록에 없습니다",
      }),
      remoteOnly("demo-remote"),
    ]);
    const line = screen.getByText("등록한 프로젝트 2개를 아직 점검하지 않았습니다");
    expect(screen.getAllByRole("tab")).toHaveLength(2);
    // 줄은 탭보다 앞에 있습니다.
    expect(
      line.compareDocumentPosition(screen.getByRole("tablist")) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    unmount();

    // 등록한 것이 모두 줄을 가지면 그 줄이 없습니다.
    renderPage(sample(), null, rows);
    expect(screen.queryByText(/아직 점검하지 않았습니다/)).not.toBeInTheDocument();
  });

  it("opening a project lists its findings by name", async () => {
    const user = userEvent.setup();
    const reports = sample();
    reports.personal!.projects = [project({ name: "데모 블로그" }), project({ name: "api" })];
    reports.personal!.findings = [
      finding({
        id: "blog.low",
        project: "데모 블로그",
        severity: "low",
        title: "블로그 낮은 문제",
      }),
      finding({
        id: "blog.high",
        project: "데모 블로그",
        severity: "high",
        title: "블로그 높은 문제",
      }),
      finding({ id: "api.one", project: "api", severity: "urgent", title: "api 문제" }),
    ];
    renderPage(reports);
    await user.click(rowOf("데모 블로그"));

    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByRole("heading", { name: "데모 블로그" })).toBeInTheDocument();
    const ids = within(dialog)
      .getAllByRole("listitem")
      .filter((li) => li.hasAttribute("data-finding"))
      .map((li) => li.getAttribute("data-finding"));
    // 이 프로젝트의 결과만, 등급 높은 순으로 보입니다.
    expect(ids).toEqual(["blog.high", "blog.low"]);
    expect(within(dialog).queryByText("api 문제")).not.toBeInTheDocument();
  });

  describe("a skipped project shows why across the row", () => {
    const reasons = [
      ["folderMissing", "폴더를 찾을 수 없어 점검하지 못했습니다"],
      ["remoteChanged", "등록한 원격 주소와 달라 점검하지 않았습니다"],
      ["unreadable", "읽지 못해 점검하지 못했습니다"],
      ["baseNotFetched", "받아 둔 기준 가지가 없어 점검하지 못했습니다"],
      ["baseBranchMissing", "그 이름의 가지가 없어 점검하지 못했습니다"],
      ["baseNotGit", "git 저장소가 아니라 기준 가지를 읽지 못했습니다"],
      ["baseSubdirMissing", "기준 가지에 이 폴더가 없어 점검하지 못했습니다"],
    ] as const;

    it.each(reasons)("%s", async (skipped, text) => {
      const user = userEvent.setup();
      const reports = sample();
      reports.personal!.projects = [project({ name: "gone", skipped }), project({ name: "fine" })];
      reports.personal!.findings = [
        finding({
          id: "collect.failed:gone",
          project: "gone",
          severity: "low",
          category: "inventory",
          title: "프로젝트를 읽지 못해 건너뜀",
        }),
      ];
      renderPage(reports, null, [projectView({ name: "gone", deployed: "container" })]);

      // 이름 칸, 스택부터 보안까지 네 칸을 합친 한 칸, 서비스 칸입니다.
      const cells = within(rowOf("gone")).getAllByRole("cell");
      expect(cells).toHaveLength(3);
      expect(cells[0]).toHaveTextContent("gone");
      expect(cells[1]).toHaveAttribute("colspan", "4");
      expect(cells[1]).toHaveTextContent(text);
      // 건너뛴 줄도 서비스 칸에 등록 정보의 떠 있는 곳을 보입니다.
      expect(cells[2]).toHaveTextContent(/^클라우드 컨테이너$/);
      // 읽지 않은 프로젝트에 "없음"·"최신" 같은 판정을 보이지 않습니다.
      for (const verdict of ["없음", "최신", "확인 못 함"]) {
        expect(within(rowOf("gone")).queryByText(verdict)).not.toBeInTheDocument();
      }
      // 다른 줄은 그대로 여섯 칸입니다.
      expect(within(rowOf("fine")).getAllByRole("cell")).toHaveLength(6);

      // 열면 같은 까닭과 이 프로젝트의 결과가 보입니다.
      await user.click(rowOf("gone"));
      const dialog = screen.getByRole("dialog");
      expect(within(dialog).getByText(text)).toBeInTheDocument();
      expect(within(dialog).getByText("프로젝트를 읽지 못해 건너뜀")).toBeInTheDocument();
    });
  });

  it("shows what was read under each project name", () => {
    const reports = sample();
    const base = project().git!;
    reports.personal!.projects = [
      project({
        name: "fetched",
        git: {
          ...base,
          branch: "release",
          head: "a1b2c3d",
          from: "remoteBase",
          lastCommitAt: "2026-11-01T00:00:00Z",
          fetchedAt: "2026-10-26T00:00:00Z",
        },
      }),
      project({ name: "unknown-base", git: { ...base, from: "folder" } }),
      project({ name: "plain-folder", isGit: false, git: null }),
    ];
    renderPage(reports);

    const fetched = within(rowOf("fetched"));
    const readText = fetched.getByText("기준 release · a1b2c3d · 3일 전 커밋");
    // 오래됨 표시는 " · "로 이어 붙고, 그 표시만 경고 색입니다.
    expect(readText.parentElement).toHaveTextContent(
      /^기준 release · a1b2c3d · 3일 전 커밋 · 받아 둔 지 9일$/,
    );
    expect(fetched.getByText("받아 둔 지 9일")).toHaveClass("text-sev-medium");
    expect(readText).not.toHaveClass("text-sev-medium");

    const unknown = within(rowOf("unknown-base"));
    const text = unknown.getByText("폴더 그대로 (기준 가지를 알 수 없음)");
    expect(text).toHaveAttribute(
      "title",
      "기준 가지를 알 수 없어 폴더를 읽었습니다. 기준 가지를 적으세요",
    );
    expect(unknown.queryByText(/받아 둔 지/)).not.toBeInTheDocument();

    const plain = within(rowOf("plain-folder"));
    expect(plain.getByText("폴더 그대로")).toBeInTheDocument();
    expect(plain.getByText("폴더 그대로")).not.toHaveAttribute("title");
  });

  it("shows the base-branch reasons on skipped rows", () => {
    const reports = sample();
    reports.personal!.projects = [
      project({ name: "gone", skipped: "baseNotFetched", git: null, isGit: false }),
    ];
    renderPage(reports);
    const gone = within(rowOf("gone"));
    expect(gone.getByText("받아 둔 기준 가지가 없어 점검하지 못했습니다")).toBeInTheDocument();
    // 점검하지 못한 줄에는 읽은 것 줄이 없습니다.
    expect(gone.getAllByRole("cell")[0]).toHaveTextContent(/^gone$/);
    expect(gone.queryByText(/폴더 그대로|기준 \S+ ·/)).not.toBeInTheDocument();
  });

  it("shows the branch that was read in the detail, with when it was fetched", async () => {
    const user = userEvent.setup();
    const base = project().git!;
    const reports = sample();
    reports.personal!.projects = [
      project({
        name: "remote",
        git: { ...base, branch: "release", from: "remoteBase", fetchedAt: "2026-11-02T00:00:00Z" },
      }),
      project({ name: "unfetched", git: { ...base, from: "remoteBase", fetchedAt: null } }),
      project({ name: "local", git: { ...base, branch: "main", from: "localBase" } }),
    ];
    renderPage(reports);

    await user.click(rowOf("remote"));
    let dialog = within(screen.getByRole("dialog"));
    expect(dialog.getByText("읽은 가지")).toBeInTheDocument();
    expect(dialog.getByText("release (기준 가지)")).toBeInTheDocument();
    expect(dialog.getByText("받아 온 때")).toBeInTheDocument();
    expect(dialog.getByText("2일 전")).toBeInTheDocument();
    await user.click(dialog.getByRole("button", { name: "닫기" }));

    await user.click(rowOf("unfetched"));
    dialog = within(screen.getByRole("dialog"));
    expect(dialog.getByText("받아 온 때")).toBeInTheDocument();
    expect(dialog.getByText("알 수 없음")).toBeInTheDocument();
    await user.click(dialog.getByRole("button", { name: "닫기" }));

    // 로컬 가지에는 받아 온 때가 없습니다.
    await user.click(rowOf("local"));
    dialog = within(screen.getByRole("dialog"));
    expect(dialog.getByText("main (기준 가지)")).toBeInTheDocument();
    expect(dialog.queryByText("받아 온 때")).not.toBeInTheDocument();
  });

  it("the table has no git column", () => {
    renderPage(sample());
    const headers = screen.getAllByRole("columnheader").map((h) => h.textContent);
    expect(headers).not.toContain("git");
    expect(headers).toEqual(["프로젝트", "스택", "런타임", "업그레이드", "보안", "서비스"]);
  });

  it("a project with only a token finding shows it in the security cell", () => {
    const reports = sample();
    reports.personal!.projects = [project({ name: "leaky" }), project({ name: "clean" })];
    reports.personal!.findings = [
      finding({
        id: "git.token-in-remote:leaky",
        project: "leaky",
        category: "secrets",
        severity: "urgent",
        title: "원격 주소에 토큰이 들어 있습니다",
      }),
    ];
    renderPage(reports);
    // 보안 칸은 다섯째 칸입니다.
    const security = within(rowOf("leaky")).getAllByRole("cell")[4];
    expect(within(security).getByText("긴급 · 1건")).toBeInTheDocument();
    expect(within(rowOf("clean")).getAllByRole("cell")[4]).toHaveTextContent("없음");
  });

  it("service_column_is_a_dash_without_a_deployed_place", () => {
    renderPage(sample());
    expect(within(rowOf("api")).getAllByRole("cell")[5]).toHaveTextContent(/^—$/);
  });

  it("shows where a project is deployed in the service column", async () => {
    const user = userEvent.setup();
    renderPage(
      {
        personal: report("personal", {
          projects: [project({ name: "demo-api" }), project({ name: "demo-tool" })],
        }),
        local: report("local", {
          projects: [project({ scope: "company", name: "demo-shop" })],
        }),
        errors: [],
      },
      null,
      [
        projectView({ name: "demo-api", deployed: "container" }),
        projectView({ name: "demo-shop", scope: "company", deployed: "demo-legacy" }),
        projectView({ name: "demo-tool" }),
      ],
    );
    const service = (name: string) => within(rowOf(name)).getAllByRole("cell")[5];
    expect(service("demo-api")).toHaveTextContent(/^클라우드 컨테이너$/);
    expect(service("demo-tool")).toHaveTextContent(/^—$/);
    await user.click(screen.getByRole("tab", { name: /회사/ }));
    expect(service("demo-shop")).toHaveTextContent(/^demo-legacy$/);
  });

  it("shows only the deployed label in the service column whatever the answer has under the server key", () => {
    // 옛 답을 흉내 낸 값이라 타입을 적지 않습니다. server 키의 보고서에서 demo-blog에는
    // 떠 있는 컨테이너 하나가, demo-docs와 demo-wiki에는 도메인만 이어져 있습니다.
    const answer = {
      personal: report("personal", {
        generatedAt: "2026-11-04T00:00:00Z",
        projects: [
          project({ name: "demo-blog" }),
          project({ name: "demo-docs" }),
          project({ name: "demo-wiki" }),
        ],
      }),
      local: null,
      server: {
        ...report("personal", { generatedAt: "2026-11-03T20:00:00Z" }),
        file: "server" as const,
        server: {
          os: {
            apt: null,
            rebootRequired: null,
            listens: [],
            disk: null,
            mem: null,
            uptimeDays: null,
            serverNames: [],
            unknown: [],
          },
          containers: [
            {
              name: "demo-blog-web",
              image: "demo/blog:1",
              state: "running" as const,
              health: "healthy",
              restarts: 0,
              composeProject: "demo-blog",
            },
          ],
          pm2: [],
          cli: [],
          unknown: [],
          links: [
            { project: "demo-blog", repos: [], containers: ["demo-blog-web"], domains: [] },
            { project: "demo-docs", repos: [], containers: [], domains: ["docs.example.com"] },
            { project: "demo-wiki", repos: [], containers: [], domains: ["wiki.example.com"] },
          ],
        },
      },
      errors: [],
    };
    renderPage(answer, null, [
      projectView({ name: "demo-blog", deployed: "demo-home" }),
      projectView({ name: "demo-docs", deployed: "container" }),
    ]);
    const service = (name: string) => within(rowOf(name)).getAllByRole("cell")[5];
    // 개인 보고서에 demo-home 구역이 없어 이름표 아래에 아직 읽지 않았다는 줄만 붙고, server 키의 글은 없습니다.
    expect(within(service("demo-blog")).getByText("demo-home")).toHaveClass("font-medium");
    expect(within(service("demo-blog")).getByText("아직 읽지 않음")).toBeInTheDocument();
    expect(service("demo-blog")).toHaveTextContent(/^demo-home아직 읽지 않음$/);
    expect(service("demo-docs")).toHaveTextContent(/^클라우드 컨테이너$/);
    // 등록 정보에 떠 있는 곳이 없는 줄은 —입니다.
    expect(service("demo-wiki")).toHaveTextContent(/^—$/);
  });

  it("shows a deploy finding on the tab badge and in the detail but not in the service column", async () => {
    const user = userEvent.setup();
    const reports = sample();
    reports.personal!.findings = [
      finding({ id: "deploy.demo:api", category: "deploy", title: "배포된 커밋이 다름" }),
    ];
    renderPage(reports);
    // deploy 분류의 결과는 탭 배지와 상세에 보이고, 서비스 칸에는 아무것도 덧붙지 않습니다.
    expect(screen.getByRole("tab", { name: /개인/ })).toHaveTextContent("조치 필요 1건");
    expect(within(rowOf("api")).getAllByRole("cell")[5]).toHaveTextContent(/^—$/);
    await user.click(screen.getByRole("button", { name: "api" }));
    expect(within(screen.getByRole("dialog")).getByText("배포된 커밋이 다름")).toBeInTheDocument();
  });

  describe("service column", () => {
    // 3분 전, 하루 전, 이틀 전입니다.
    const READ_AT = "2026-11-03T23:57:00Z";
    const ONE_DAY_AGO = "2026-11-03T00:00:00Z";
    const TWO_DAYS_AGO = "2026-11-02T00:00:00Z";
    // 견줌에서 결과와 수만 바꿔 씁니다.
    const BASE = { reason: null, base: "main", baseCommit: "a1b2c3d" } as const;
    const SAME: DeployCompare = { ...BASE, result: "same", behind: 0, ahead: 0 };
    const BEHIND: DeployCompare = { ...BASE, result: "behind", behind: 3, ahead: 0 };
    const SEE_THE_TAB = "프로그램 관리의 demo-home 탭에서 봅니다";

    // 프로그램 메뉴의 deploy.* 결과입니다. 이름은 deploy.<kind>:<서버>/<path>이고 project는 path의 첫 조각입니다.
    function deployFinding(
      kind: "mismatch" | "container" | "gone" | "repo-token",
      path: string,
      overrides: Partial<Finding> = {},
      server = "demo-home",
    ): Finding {
      return finding({
        id: `deploy.${kind}:${server}/${path}`,
        menu: "program",
        category: "deploy",
        scope: "personal",
        host: server,
        project: path.split("/")[0],
        ...overrides,
      });
    }

    // 개인 보고서에 프로젝트 줄과 장비 구역과 결과를 담습니다. 회사 보고서는 없습니다.
    function personalReports(
      names: string[],
      devices: DeviceSection[],
      findings: Finding[] = [],
    ): ReportsResponse {
      return {
        personal: report("personal", {
          projects: names.map((name) => project({ name })),
          devices,
          findings,
        }),
        local: null,
        errors: [],
      };
    }

    // 줄의 서비스 칸(여섯째 칸)입니다.
    function serviceOf(name: string): HTMLElement {
      return within(rowOf(name)).getAllByRole("cell")[5];
    }

    // 서비스 칸의 둘째 줄 전체입니다. 앞 글을 감싼 요소의 부모입니다.
    function secondLineOf(name: string, head: string): HTMLElement {
      return within(serviceOf(name)).getByText(head).parentElement!;
    }

    it("adds the server line under the deployed label", () => {
      const blog = deployedProject({
        name: "demo-blog",
        lastSeenAt: READ_AT,
        compare: BEHIND,
        containers: [
          deployedContainer({ name: "demo-blog-web-1" }),
          deployedContainer({ name: "demo-blog-db-1", service: "db" }),
        ],
      });
      const api = deployedProject({
        name: "demo-api",
        lastSeenAt: READ_AT,
        compare: SAME,
        containers: [deployedContainer({ name: "demo-api-web-1" })],
      });
      const names = [
        "demo-blog",
        "demo-api",
        "demo-wiki",
        "demo-tools",
        "demo-cli",
        "demo-lib",
        "demo-photos",
        "demo-shop",
      ];
      renderPage(
        personalReports(
          names,
          [
            deviceSection({
              name: "demo-home",
              deploy: deploySection({
                readAt: READ_AT,
                unsorted: 0,
                projects: [blog, api, missingProject({ name: "demo-wiki" })],
              }),
            }),
            deviceSection({ name: "demo-nas", state: "unreachable" }),
            deviceSection({
              name: "demo-server",
              deploy: deploySection({ state: "no-permission", readAt: null, projects: [] }),
            }),
          ],
          [deployFinding("container", "demo-blog/demo-blog-web-1", { severity: "medium" })],
        ),
        null,
        [
          projectView({ name: "demo-blog", deployed: "demo-home" }),
          projectView({ name: "demo-api", deployed: "demo-home" }),
          projectView({ name: "demo-wiki", deployed: "demo-home" }),
          projectView({ name: "demo-tools", deployed: "demo-home" }),
          projectView({ name: "demo-cli", deployed: "container" }),
          projectView({ name: "demo-lib" }),
          projectView({ name: "demo-photos", deployed: "demo-nas" }),
          projectView({ name: "demo-shop", deployed: "demo-server" }),
        ],
      );
      expect(serviceOf("demo-blog")).toHaveTextContent(
        /^demo-home3커밋 뒤 · ● 컨테이너 2개 가운데 1개 문제$/,
      );
      expect(serviceOf("demo-api")).toHaveTextContent(/^demo-home같음 · ● 컨테이너 1개$/);
      expect(serviceOf("demo-wiki")).toHaveTextContent(/^demo-home찾지 못함$/);
      expect(serviceOf("demo-tools")).toHaveTextContent(/^demo-home아직 읽지 않음$/);
      expect(serviceOf("demo-cli")).toHaveTextContent(/^클라우드 컨테이너$/);
      expect(serviceOf("demo-lib")).toHaveTextContent(/^—$/);
      expect(serviceOf("demo-photos")).toHaveTextContent(/^demo-nas닿지 못함$/);
      expect(serviceOf("demo-shop")).toHaveTextContent(/^demo-server읽지 못함$/);
      // 읽지 못함의 title은 그 서버의 까닭 문장이고, 닿지 못함에는 title이 없습니다.
      expect(secondLineOf("demo-shop", "읽지 못함")).toHaveAttribute(
        "title",
        "그 계정으로는 docker를 쓸 권한이 없습니다.",
      );
      expect(secondLineOf("demo-photos", "닿지 못함")).not.toHaveAttribute("title");
      // 새로 읽은 줄은 흐리지 않고 줄 전체의 title도 없습니다.
      const fresh = secondLineOf("demo-api", "같음");
      expect(fresh).not.toHaveClass(DIMMED);
      expect(fresh).not.toHaveAttribute("title");
      // 서버가 보낸 글로 링크를 만들지 않고, 읽지 못한 것을 "없음"·"없습니다"로 말하지 않습니다.
      expect(within(screen.getByRole("table")).queryAllByRole("link")).toHaveLength(0);
      for (const name of names) {
        expect(serviceOf(name).textContent).not.toMatch(/없음|없습니다/);
      }
    });

    it("dims an old server line with when it was read", () => {
      renderPage(
        personalReports(
          ["demo-api"],
          [
            deviceSection({
              name: "demo-home",
              deploy: deploySection({
                state: "timeout",
                readAt: TWO_DAYS_AGO,
                unsorted: 0,
                projects: [
                  deployedProject({
                    name: "demo-api",
                    lastSeenAt: TWO_DAYS_AGO,
                    compare: SAME,
                    containers: [deployedContainer({ name: "demo-api-web-1" })],
                  }),
                ],
              }),
            }),
          ],
        ),
        null,
        [projectView({ name: "demo-api", deployed: "demo-home" })],
      );
      expect(serviceOf("demo-api")).toHaveTextContent(/^demo-home같음 · ● 컨테이너 1개$/);
      const line = secondLineOf("demo-api", "같음");
      expect(line).toHaveClass(DIMMED);
      expect(line).toHaveAttribute("title", "2일 전에 읽은 결과입니다");
      // 첫 줄의 이름표는 흐리지 않습니다.
      expect(within(serviceOf("demo-api")).getByText("demo-home")).not.toHaveClass(DIMMED);
    });

    it("marks a kept row as possibly not found by its last seen time", () => {
      const kept = (name: string) =>
        deployedProject({
          name,
          lastSeenAt: TWO_DAYS_AGO,
          compare: SAME,
          containers: [deployedContainer({ name: `${name}-web-1` })],
        });
      renderPage(
        personalReports(
          ["demo-api", "demo-photos"],
          [
            // 표는 새 값이고 이 줄만 지난 줄입니다.
            deviceSection({
              name: "demo-home",
              deploy: deploySection({
                readAt: ONE_DAY_AGO,
                unsorted: 0,
                projects: [kept("demo-api")],
              }),
            }),
            // 닿지 못해 표도 지난 값입니다. 둘 다면 지난 줄의 것을 따릅니다.
            deviceSection({
              name: "demo-nas",
              state: "unreachable",
              deploy: deploySection({
                readAt: ONE_DAY_AGO,
                unsorted: 0,
                projects: [kept("demo-photos")],
              }),
            }),
          ],
        ),
        null,
        [
          projectView({ name: "demo-api", deployed: "demo-home" }),
          projectView({ name: "demo-photos", deployed: "demo-nas" }),
        ],
      );
      expect(serviceOf("demo-api")).toHaveTextContent(
        /^demo-home같음 · ● 컨테이너 1개 · 찾지 못했을 수 있음$/,
      );
      expect(serviceOf("demo-photos")).toHaveTextContent(
        /^demo-nas같음 · ● 컨테이너 1개 · 찾지 못했을 수 있음$/,
      );
      for (const name of ["demo-api", "demo-photos"]) {
        const line = secondLineOf(name, "같음");
        expect(line).toHaveClass(DIMMED);
        expect(line).toHaveAttribute(
          "title",
          "서버의 답을 다 읽지 못해 찾지 못했을 수 있습니다 (마지막으로 본 때: 2일 전)",
        );
      }
    });

    it("keeps only the label on the company tab and for containers", async () => {
      const user = userEvent.setup();
      // 두 보고서 모두에 demo-legacy의 떠 있는 것이 있어도 회사 탭에는 둘째 줄이 없습니다.
      const legacy = deviceSection({
        name: "demo-legacy",
        deploy: deploySection({
          readAt: READ_AT,
          unsorted: 0,
          projects: [deployedProject({ name: "demo-shop", lastSeenAt: READ_AT, compare: SAME })],
        }),
      });
      renderPage(
        {
          personal: report("personal", {
            projects: [project({ name: "demo-cli" })],
            devices: [legacy],
          }),
          local: report("local", {
            projects: [project({ scope: "company", name: "demo-shop" })],
            devices: [legacy],
          }),
          errors: [],
        },
        null,
        [
          projectView({ name: "demo-cli", deployed: "container" }),
          projectView({ name: "demo-shop", scope: "company", deployed: "demo-legacy" }),
        ],
      );
      expect(serviceOf("demo-cli")).toHaveTextContent(/^클라우드 컨테이너$/);
      await user.click(screen.getByRole("tab", { name: /회사/ }));
      expect(serviceOf("demo-shop")).toHaveTextContent(/^demo-legacy$/);
    });

    it("counts no deploy finding on the project tab and shows no badge in the cell", () => {
      renderPage(
        personalReports(
          ["demo-blog"],
          [
            deviceSection({
              name: "demo-home",
              deploy: deploySection({
                readAt: READ_AT,
                unsorted: 0,
                projects: [
                  deployedProject({
                    name: "demo-blog",
                    lastSeenAt: READ_AT,
                    compare: BEHIND,
                    containers: [deployedContainer({ name: "demo-blog-web-1" })],
                  }),
                ],
              }),
            }),
          ],
          [
            deployFinding("mismatch", "demo-blog", { severity: "medium" }),
            deployFinding("container", "demo-blog/demo-blog-web-1", { severity: "urgent" }),
          ],
        ),
        null,
        [projectView({ name: "demo-blog", deployed: "demo-home" })],
      );
      // 프로그램 메뉴의 결과라 프로젝트 탭의 수에 들지 않습니다.
      expect(screen.getByRole("tab", { name: /개인/ })).not.toHaveTextContent("조치 필요");
      // 칸에는 배지(알약)가 없고 글 색과 점과 title로만 알립니다.
      const cell = serviceOf("demo-blog");
      expect(cell).toHaveTextContent(/^demo-home3커밋 뒤 · ● 컨테이너 1개 가운데 1개 문제$/);
      expect(cell.querySelector(".rounded-full")).toBeNull();
      const head = within(cell).getByText("3커밋 뒤");
      expect(head).toHaveClass("text-sev-medium");
      expect(head).toHaveAttribute("title", SEE_THE_TAB);
      expect(within(cell).getByText("●")).toHaveClass("text-sev-urgent");
      expect(within(cell).getByText("컨테이너 1개 가운데 1개 문제")).toHaveAttribute(
        "title",
        SEE_THE_TAB,
      );
    });

    it("never paints the same compare green in the service column", () => {
      // 서버 탭에서는 같음이 초록인 줄입니다: 근원이 이미지 라벨이고 일부가 아니며 가르지 못한 묶음이 없습니다.
      renderPage(
        personalReports(
          ["demo-api"],
          [
            deviceSection({
              name: "demo-home",
              deploy: deploySection({
                readAt: READ_AT,
                unsorted: 0,
                unregistered: [],
                projects: [
                  deployedProject({
                    name: "demo-api",
                    lastSeenAt: READ_AT,
                    commit: {
                      value: "4f2a9c1" + "0".repeat(33),
                      source: "image-label",
                      partial: false,
                    },
                    compare: SAME,
                    containers: [deployedContainer({ name: "demo-api-web-1" })],
                  }),
                ],
              }),
            }),
          ],
        ),
        null,
        [projectView({ name: "demo-api", deployed: "demo-home" })],
      );
      const cell = serviceOf("demo-api");
      expect(within(cell).getByText("같음")).not.toHaveClass("text-ok");
      // 점은 컨테이너의 상태만 말하므로 초록일 수 있습니다.
      expect(within(cell).getByText("●")).toHaveClass("text-ok");
    });
  });
});
