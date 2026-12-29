import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import { NO_REPORTS_MESSAGE } from "../components/EmptyState";
import { REGISTER_THIS_NOTE } from "../lib/devices";
import { NO_UPDATES } from "../lib/update";
import {
  config,
  deploySection,
  deviceSection,
  deviceView,
  finding,
  itemView,
  program,
  report,
  updateLog,
  updateRecord,
} from "../test/fixtures";
import type {
  AheadOf,
  ConfigResponse,
  DeviceSection,
  DeviceView,
  Finding,
  ProgramVersion,
  ReportsResponse,
} from "../types";
import { DIMMED, ProgramsPage } from "./ProgramsPage";

const NOW = new Date("2026-11-04T12:00:00Z");
// [Q1] 개인 서버 탭의 단추 둘이 쓰는 값입니다. 이 파일의 시험은 단추를 누르지 않습니다.
const ACTIONS = {
  refresh: async () => {},
  reportError: () => {},
  checking: false,
  updates: NO_UPDATES,
};

const MAC = deviceView({ name: "demo-mac", kind: "pc", scope: "company", isThis: true });
const MINI = deviceView({ name: "demo-mini", kind: "pc", scope: "company" });
const HOME = deviceView({ name: "demo-home", kind: "server", scope: "personal" });
// ssh 별칭이 있는 다른 장비입니다.
const MINI_SSH = { ...MINI, ssh: "demo-mini" };

// 이 장비를 표시해 둔 설정입니다.
function configOf(...devices: DeviceView[]): ConfigResponse {
  return config({ devices, thisDevice: devices.find((d) => d.isThis)?.name ?? null });
}

// 장비의 프로그램 finding: 이름은 program.<규칙>:<장비 이름>/<프로그램>, host는 장비 이름입니다.
function programFinding(
  rule: "eol" | "outdated",
  name: string,
  overrides: Partial<Finding> = {},
  device = "demo-mac",
): Finding {
  return finding({
    id: `program.${rule}:${device}/${name}`,
    scope: "company",
    menu: "program",
    severity: "medium",
    category: "version",
    project: null,
    host: device,
    ...overrides,
  });
}

// 이 장비를 점검한 시각입니다. 프로그램 줄이 있는 보고서에는 이 장비 구역이 있고, 그 구역의 두 시각이 이 시각입니다.
const CHECKED_AT = "2026-11-04T11:00:00Z";

function reportsWith(programs: ProgramVersion[], findings: Finding[] = []): ReportsResponse {
  return {
    personal: report("personal"),
    local: report("local", {
      findings,
      devices: [deviceSection({ triedAt: CHECKED_AT, checkedAt: CHECKED_AT, programs })],
    }),
    errors: [],
  };
}

// 장비 구역 하나입니다. 기본값은 CHECKED_AT에 PATH까지 읽은 구역입니다.
function deviceSectionFor(name: string, overrides: Partial<DeviceSection> = {}): DeviceSection {
  return {
    name,
    state: "read",
    reason: null,
    triedAt: CHECKED_AT,
    checkedAt: CHECKED_AT,
    shellPath: "ok",
    programs: [],
    ...overrides,
  };
}
// 회사 보고서(local.json)에 장비 구역과 결과를 담습니다.
function sectionReports(devices: DeviceSection[], findings: Finding[] = []): ReportsResponse {
  return {
    personal: report("personal"),
    local: report("local", { devices, findings }),
    errors: [],
  };
}

function renderPage(
  reports: ReportsResponse | null,
  error: string | null = null,
  cfg: ConfigResponse | null = configOf(MAC),
) {
  return render(
    <ProgramsPage reports={reports} config={cfg} error={error} now={NOW} {...ACTIONS} />,
  );
}

function rowOf(name: string): HTMLElement {
  return screen.getByRole("row", { name: new RegExp(`^${name}\\b`) });
}

afterEach(() => {
  vi.useRealTimers();
});

describe("ProgramsPage", () => {
  it("shows_the_program_status_from_the_report", () => {
    renderPage(
      reportsWith(
        [
          program({ name: "node", version: "18.0.0", latest: "18.20.8", status: "eol" }),
          program({ name: "claude", version: "1.0.0", latest: "2.0.0", status: "major" }),
          program({ name: "codex", version: "1.0.0", latest: "1.1.0", status: "behind" }),
          program({ name: "gh", version: "2.0.0", latest: "2.0.0", status: "latest" }),
          program({ name: "rustc", version: "1.80.0", latest: null, status: "unknown" }),
        ],
        [
          programFinding("eol", "node"),
          programFinding("outdated", "claude", { severity: "medium" }),
          programFinding("outdated", "codex", { severity: "low" }),
        ],
      ),
    );
    expect(screen.getAllByRole("columnheader").map((h) => h.textContent)).toEqual([
      "이름",
      "설치 버전",
      "최신",
      "상태",
      "설치 방법",
      "업데이트 방식",
    ]);

    expect(within(rowOf("node")).getByText("지원 종료")).toBeInTheDocument();
    expect(within(rowOf("claude")).getByText("메이저 뒤처짐")).toBeInTheDocument();
    expect(within(rowOf("codex")).getByText("뒤처짐")).toBeInTheDocument();
    expect(within(rowOf("gh")).getByText("최신")).toBeInTheDocument();
    expect(within(rowOf("rustc")).getByText("최신 확인 안 함")).toBeInTheDocument();
    // 칸이 없는 지원 종료 줄에는 글이 없습니다.
    expect(within(rowOf("node")).queryByText(/지원이 끝났습니다/)).not.toBeInTheDocument();

    // 버전 열: 설치 버전과 최신
    const claude = within(rowOf("claude"));
    expect(claude.getByText("1.0.0")).toBeInTheDocument();
    expect(claude.getByText("2.0.0")).toBeInTheDocument();
  });

  it("shows_latest_missed_only_for_rows_with_the_field", () => {
    renderPage(
      reportsWith([
        program({
          name: "gh",
          version: "2.89.0",
          latest: null,
          status: "unknown",
          latestMissed: true,
        }),
        program({ name: "demo-cli", version: "1.0.0", latest: null, status: "unknown" }),
      ]),
    );
    const gh = within(rowOf("gh"));
    expect(gh.getByText("최신 못 읽음")).toBeInTheDocument();
    expect(gh.getByText(/^최신을 읽는 곳은 있지만 이번 점검에서/)).toBeInTheDocument();
    const cli = within(rowOf("demo-cli"));
    expect(cli.getByText("최신 확인 안 함")).toBeInTheDocument();
    expect(cli.queryByText(/최신을 읽는 곳은 있지만/)).not.toBeInTheDocument();
    // 색은 `unknown`의 배지와 같습니다.
    expect(gh.getByText("최신 못 읽음").className).toBe(cli.getByText("최신 확인 안 함").className);
  });

  it("the_status_comes_only_from_the_report_not_from_findings_or_versions", () => {
    // 상태를 정하는 규칙(finding 우선, 버전 비교)은 Rust에 있습니다. 화면은 status만 봅니다.
    renderPage(
      reportsWith(
        [program({ name: "node", version: "99.0.0", latest: "1.0.0", status: "latest" })],
        [programFinding("eol", "node")],
      ),
    );
    expect(within(rowOf("node")).getByText("최신")).toBeInTheDocument();
    expect(within(rowOf("node")).queryByText("지원 종료")).not.toBeInTheDocument();
  });

  it("shows_version_unknown_when_the_version_could_not_be_read", () => {
    renderPage(
      reportsWith([program({ name: "gh", version: null, latest: "2.0.0", status: "unread" })]),
    );
    expect(within(rowOf("gh")).getByText("읽지 못함")).toBeInTheDocument();
    expect(screen.queryByText("설치 안 됨")).not.toBeInTheDocument();
  });

  it("shows the read file under the name and opens the real file and other copies", async () => {
    const user = userEvent.setup();
    renderPage(
      reportsWith([
        program({
          name: "docker",
          version: "27.5.1",
          latest: "27.5.1",
          status: "eol",
          file: "~/.rd/bin/docker",
          real: "/Applications/Demo Desktop.app/Contents/Resources/resources/darwin/bin/docker",
          install: { kind: "app", detail: "Demo Desktop" },
          others: [
            {
              file: "/opt/homebrew/bin/docker",
              real: "/opt/homebrew/Cellar/docker/29.1.3/bin/docker",
              install: { kind: "brew-formula", detail: "docker" },
            },
          ],
          ended: { cycle: "27", on: "2025-05-03", newest: "29.10.1" },
        }),
        program({
          name: "demo-tool",
          file: "~/.local/bin/demo-tool",
          real: null,
          install: { kind: "plain-file", detail: null },
          others: [],
        }),
        program({
          name: "demo-cli",
          file: "~/bin/demo-cli",
          real: null,
          install: { kind: "plain-file", detail: null },
          others: [
            {
              file: "/opt/demo/bin/demo-cli",
              real: null,
              install: { kind: "unknown", detail: null },
            },
          ],
        }),
      ]),
    );
    const docker = within(rowOf("docker"));
    expect(docker.getByText("앱 (Demo Desktop)")).toBeInTheDocument();
    const summary = docker.getByText("~/.rd/bin/docker · 다른 사본 1개");
    const lines = [
      "실제 파일 /Applications/Demo Desktop.app/Contents/Resources/resources/darwin/bin/docker",
      "다른 사본 /opt/homebrew/bin/docker → /opt/homebrew/Cellar/docker/29.1.3/bin/docker · Homebrew (docker)",
      "PATH에서 뒤에 있어 터미널에서는 위의 파일이 실행됩니다.",
    ].map((text) => docker.getByText(text));
    const remark = docker.getByText(
      "27.x는 2025-05-03에 지원이 끝났습니다. 지원 중인 가장 새 버전은 29.10.1입니다.",
    );
    // 접힌 줄에서도 보이고, 펼치는 상자 밖에 있으며, 경로용 줄바꿈을 쓰지 않습니다. 제 class로 줄을 바꾸고 낱말 사이에서만 끊습니다.
    expect(remark).toBeVisible();
    expect(remark.closest("details")).toBeNull();
    expect(remark.className).not.toContain("break-all");
    expect(remark).toHaveClass("whitespace-normal", "break-keep");
    // 읽은 파일의 글(펼치는 상자 전체) 뒤에 옵니다.
    for (const node of [summary, ...lines]) {
      expect(node.compareDocumentPosition(remark) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    }
    // 처음에는 접혀 요약만 보입니다.
    expect(summary).toBeVisible();
    for (const line of lines) expect(line).not.toBeVisible();
    await user.click(summary);
    for (const line of lines) expect(line).toBeVisible();
    expect(remark).toBeVisible(); // 펼친 뒤에도 보입니다.
    // 실제 파일이 같고 다른 사본이 없으면 펼치지 않는 작은 글입니다.
    const plain = within(rowOf("demo-tool")).getByText("~/.local/bin/demo-tool");
    expect(plain).toBeVisible();
    expect(plain.closest("details")).toBeNull();
    expect(within(rowOf("demo-tool")).getByText("직접 둔 파일")).toBeInTheDocument();
    // 다른 사본의 실제 파일을 모르면 → 조각을 뺍니다. 읽은 파일의 실제 파일 줄도 없습니다.
    const cli = within(rowOf("demo-cli"));
    expect(cli.getByText("~/bin/demo-cli · 다른 사본 1개")).toBeVisible();
    expect(cli.getByText("다른 사본 /opt/demo/bin/demo-cli · 알 수 없음")).toBeInTheDocument();
    expect(cli.queryByText(/^실제 파일/)).not.toBeInTheDocument();
  });

  it("shows an unread row with its last value and when it was read", async () => {
    const user = userEvent.setup();
    renderPage(
      reportsWith([
        program({
          name: "claude",
          version: "2.1.3",
          latest: "2.1.5",
          status: "unread",
          problem: "failed",
          readAt: "2026-11-04T09:00:00Z",
          file: "~/.local/bin/claude",
          real: "~/.local/share/claude/versions/2.1.3",
          install: { kind: "claude-native", detail: "2.1.3" },
          others: [],
        }),
        program({
          name: "gh",
          version: "2.85.0",
          latest: "2.106.1",
          status: "behind",
          file: null,
          real: null,
          install: null,
          others: [],
        }),
      ]),
    );
    const claude = within(rowOf("claude"));
    expect(claude.getByText("읽지 못함")).toBeInTheDocument();
    expect(claude.getByText("Claude 설치 프로그램")).toBeInTheDocument();
    // 지난 버전과 최신은 제 칸에 흐리게 남습니다. 흐림은 한 상수입니다.
    expect(DIMMED).toBe("opacity-55");
    expect(claude.getByText("2.1.3")).toHaveClass(DIMMED);
    expect(claude.getByText("2.1.5")).toHaveClass(DIMMED);
    expect(within(rowOf("gh")).getByText("2.85.0")).not.toHaveClass(DIMMED);
    // 이름 아래 글 전체가 펼치는 줄의 요약입니다.
    const summary = claude.getByText(
      "~/.local/bin/claude · 버전을 묻는 명령이 실패했습니다 · 지난 값 2.1.3 (3시간 전)",
    );
    const real = claude.getByText("실제 파일 ~/.local/share/claude/versions/2.1.3");
    expect(real).not.toBeVisible();
    await user.click(summary);
    expect(real).toBeVisible();
  });

  it("shows dashes and the PATH hint on an absent row", () => {
    const absent: Partial<ProgramVersion> = {
      status: "absent",
      version: null,
      latest: null,
      file: null,
      real: null,
      install: null,
      others: [],
    };
    const cfg = config({
      devices: [MAC],
      thisDevice: "demo-mac",
      items: [
        itemView({ name: "rustc", device: "demo-mac", updateText: "안내만 (런타임 기본)" }),
        itemView({ name: "demo-cli", command: "~/bin/demo-cli", device: "demo-mac" }),
        // 다른 장비의 같은 이름 항목은 보지 않습니다.
        itemView({ name: "rustc", command: "/opt/demo/bin/rustc", device: "demo-mini" }),
      ],
    });
    renderPage(
      reportsWith([
        program({ name: "rustc", ...absent }),
        program({ name: "demo-cli", ...absent }),
      ]),
      null,
      cfg,
    );
    const rustc = within(rowOf("rustc"));
    // 이 장비의 rustc 항목이 있어 업데이트 방식 칸은 서버가 준 글입니다.
    expect(
      rustc
        .getAllByRole("cell")
        .slice(1)
        .map((cell) => cell.textContent),
    ).toEqual(["—", "—", "없음", "—", "안내만 (런타임 기본)"]);
    expect(
      rustc.getByText("셸의 PATH에서 찾지 못했습니다. 설치돼 있다면 항목의 명령에 경로를 적으세요"),
    ).toBeVisible();
    expect(within(rowOf("demo-cli")).getByText("적어 둔 경로에 파일이 없습니다")).toBeVisible();
  });

  it("says under the name where the latest that the install is ahead of was read", () => {
    renderPage(
      reportsWith([
        program({
          name: "claude",
          version: "2.1.342",
          latest: "2.1.341",
          status: "latest",
          file: "~/.local/bin/claude",
          install: { kind: "claude-native", detail: "2.1.342" },
          aheadOf: "github",
        }),
        // 설치가 최신보다 높아도 칸이 없으면 글이 없습니다.
        program({ name: "gh", version: "9.0.0", latest: "1.0.0", status: "latest" }),
        // 읽은 파일의 글이 없는 줄에서는 이름 바로 아래입니다.
        program({
          name: "codex",
          version: "2.0.0",
          latest: "1.0.0",
          status: "latest",
          aheadOf: "npm",
        }),
        // 모르는 낱말에는 글이 없습니다.
        program({
          name: "pm2",
          version: "2.0.0",
          latest: "1.0.0",
          status: "latest",
          aheadOf: "demo" as AheadOf,
        }),
        program({ name: "demo-gone", status: "absent", version: null, latest: null }),
        program({
          name: "demo-cli",
          version: "1.0.0",
          latest: "1.0.0",
          status: "unread",
          problem: "failed",
        }),
      ]),
    );
    const claude = within(rowOf("claude"));
    const remark = claude.getByText("설치 버전이 GitHub 릴리스에서 읽은 최신보다 높습니다.");
    expect(remark).toBeVisible();
    expect(remark.className).not.toContain("break-all");
    expect(remark).toHaveClass("whitespace-normal", "break-keep");
    expect(
      claude.getByText("~/.local/bin/claude").compareDocumentPosition(remark) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(
      within(rowOf("codex")).getByText("설치 버전이 npm에서 읽은 최신보다 높습니다."),
    ).toBeVisible();
    for (const name of ["gh", "pm2", "demo-gone", "demo-cli"]) {
      expect(within(rowOf(name)).queryByText(/읽은 최신보다 높습니다/)).not.toBeInTheDocument();
    }
  });

  it("shows_suggestions_as_guidance_without_running_anything", () => {
    renderPage(
      reportsWith(
        [program({ name: "claude", version: "1.0.0", latest: "2.0.0" }), program({ name: "gh" })],
        [programFinding("outdated", "claude", { suggestion: "claude update" })],
      ),
    );
    const claude = within(rowOf("claude"));
    expect(claude.getByText("demo-mac에서")).toBeInTheDocument();
    expect(claude.getByText("claude update").tagName).toBe("CODE");
    expect(claude.getByRole("button", { name: "복사" })).toBeInTheDocument();
    // 명령이 없는 줄에는 복사 단추가 없습니다.
    expect(within(rowOf("gh")).queryByRole("button", { name: "복사" })).not.toBeInTheDocument();
  });

  it("does not offer a system-ops command or the button on a locked row", () => {
    const command = (name: string) => `system-ops update program '${name}' --device 'demo-mac'`;
    const behind = { version: "1.0.0", latest: "1.1.0", status: "behind" } as const;
    renderPage(
      reportsWith(
        [
          program({ name: "claude", ...behind, updatable: { ok: true } }),
          program({ name: "codex", ...behind, updatable: { ok: true } }),
          program({ name: "gh", ...behind }),
        ],
        [
          programFinding("outdated", "claude", { suggestion: command("claude") }),
          programFinding("outdated", "codex", { suggestion: command("codex") }),
          programFinding("outdated", "gh", { suggestion: "brew upgrade gh" }),
        ],
      ),
      null,
      config({
        devices: [MAC],
        thisDevice: "demo-mac",
        items: [
          itemView({ name: "claude", device: "demo-mac", update: "never" }),
          itemView({ name: "codex", device: "demo-mac", update: "notify" }),
          itemView({ name: "gh", device: "demo-mac", update: "never" }),
        ],
      }),
    );
    // 올리기가 거절할 명령이라 앞 글까지 보이지 않습니다.
    const claude = within(rowOf("claude"));
    expect(claude.getAllByRole("cell").at(-1)?.textContent).toBe("안내만 (잠금)");
    expect(claude.queryByRole("button")).not.toBeInTheDocument();
    // 업데이트 방식만 다른 줄에는 있습니다.
    const codex = within(rowOf("codex"));
    expect(codex.getByText(command("codex"))).toBeInTheDocument();
    expect(codex.getByRole("button", { name: "복사" })).toBeInTheDocument();
    // 손으로 치는 다른 명령은 잠근 줄이어도 그대로 안내합니다.
    const gh = within(rowOf("gh"));
    expect(gh.getByText("brew upgrade gh")).toBeInTheDocument();
    expect(gh.getByRole("button", { name: "복사" })).toBeInTheDocument();
  });

  it("copy_button_copies_suggestion", async () => {
    const user = userEvent.setup();
    renderPage(
      reportsWith(
        [program({ name: "claude", version: "1.0.0", latest: "2.0.0" })],
        [programFinding("outdated", "claude", { suggestion: "claude update" })],
      ),
    );
    await user.click(screen.getByRole("button", { name: "복사" }));
    expect(await navigator.clipboard.readText()).toBe("claude update");
    expect(screen.getByText("복사했습니다")).toBeInTheDocument();
  });

  it("hides_the_copied_note_after_two_seconds", async () => {
    // 가짜 시계만 씁니다. 진짜 시간이 섞이지 않아 시험이 흔들리지 않습니다.
    vi.useFakeTimers();
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    try {
      renderPage(
        reportsWith(
          [program({ name: "claude", version: "1.0.0", latest: "2.0.0" })],
          [programFinding("outdated", "claude", { suggestion: "claude update" })],
        ),
      );
      fireEvent.click(screen.getByRole("button", { name: "복사" }));
      // 이미 끝난 약속(Promise)의 뒤처리를 비워서, 복사 성공 상태가 화면에 반영되게 합니다.
      await act(async () => {});
      expect(writeText).toHaveBeenCalledWith("claude update");
      expect(screen.getByText("복사했습니다")).toBeInTheDocument();

      act(() => {
        vi.advanceTimersByTime(1999);
      });
      expect(screen.getByText("복사했습니다")).toBeInTheDocument();
      act(() => {
        vi.advanceTimersByTime(1);
      });
      expect(screen.queryByText("복사했습니다")).not.toBeInTheDocument();
    } finally {
      Reflect.deleteProperty(navigator, "clipboard");
    }
  });

  it("selects_the_text_when_clipboard_write_is_rejected", async () => {
    const user = userEvent.setup();
    renderPage(
      reportsWith(
        [program({ name: "claude", version: "1.0.0", latest: "2.0.0" })],
        [programFinding("outdated", "claude", { suggestion: "claude update" })],
      ),
    );
    vi.spyOn(navigator.clipboard, "writeText").mockRejectedValue(new Error("denied"));
    await user.click(screen.getByRole("button", { name: "복사" }));
    expect(window.getSelection()?.toString()).toBe("claude update");
    expect(screen.queryByText("복사했습니다")).not.toBeInTheDocument();
  });

  it("has one tab per registered device even when the answer carries a report under the server key", () => {
    // 옛 답을 흉내 낸 값이라 타입을 적지 않습니다.
    const answer = {
      ...reportsWith([program()]),
      server: { ...report("personal"), file: "server" as const },
    };
    renderPage(answer, null, configOf(MAC, HOME));
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual(["demo-mac", "demo-home"]);
  });

  it("shows this device's programs from the report of its scope", async () => {
    const user = userEvent.setup();
    const home = { ...HOME, isThis: true };
    renderPage(
      {
        personal: report("personal", {
          devices: [
            deviceSection({
              name: "demo-home",
              triedAt: CHECKED_AT,
              checkedAt: CHECKED_AT,
              programs: [
                program({
                  name: "node",
                  version: "18.0.0",
                  latest: "18.20.8",
                  status: "eol",
                  ended: { cycle: "18", on: "2025-04-30", newest: null },
                }),
              ],
            }),
          ],
          findings: [
            programFinding(
              "eol",
              "node",
              { suggestion: "brew upgrade node", scope: "personal" },
              "demo-home",
            ),
          ],
        }),
        // local.json의 같은 이름 프로그램은 쓰지 않습니다.
        local: report("local", {
          devices: [
            deviceSection({
              name: "demo-home",
              programs: [program({ name: "node", version: "1.0.0", latest: "1.0.0" })],
            }),
          ],
        }),
        errors: [],
      },
      null,
      configOf({ ...MAC, isThis: false }, home),
    );
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual([
      "demo-home1조치 필요 1건",
      "demo-mac",
    ]);
    const node = within(rowOf("node"));
    expect(node.getByText("지원 종료")).toBeInTheDocument();
    expect(node.getByText("18.0.0")).toBeInTheDocument();
    expect(node.getByText("brew upgrade node")).toBeInTheDocument();
    expect(node.getByText("18.x는 2025-04-30에 지원이 끝났습니다.")).toBeVisible();
    expect(screen.queryByText("1.0.0")).not.toBeInTheDocument();
    // ssh 별칭이 없는 다른 장비의 탭은 표를 보이지 않습니다.
    await user.click(screen.getByRole("tab", { name: "demo-mac" }));
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
  });

  // 보고서에는 장비마다 구역이 있어, 이 장비 이름의 구역 줄만 보이고 없음·읽지 못함은 회색 배지입니다.
  it("reads the rows of the section named after this device", () => {
    renderPage({
      personal: report("personal"),
      local: report("local", {
        devices: [
          deviceSection({ name: "demo-mini", programs: [program({ name: "demo-other" })] }),
          deviceSection({
            programs: [
              program({ name: "demo-gone", status: "absent", version: null, latest: null }),
              program({ name: "gh", status: "unread", version: null }),
            ],
          }),
        ],
      }),
      errors: [],
    });
    expect(within(rowOf("demo-gone")).getByText("없음")).toHaveClass("bg-muted");
    expect(within(rowOf("gh")).getByText("읽지 못함")).toHaveClass("bg-muted");
    expect(screen.queryByText("demo-other")).not.toBeInTheDocument();
  });

  it("says there are no results when the report of this device's scope is missing", () => {
    // 회사 장비인데 personal.json만 있습니다.
    renderPage({ personal: report("personal"), local: null, errors: [] });
    expect(screen.getByText(NO_REPORTS_MESSAGE)).toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
  });

  it("등록한 프로그램이 없으면 그렇게 알리고 등록 화면으로 가는 길을 보인다", () => {
    // 이 장비를 점검했는데(이 장비 구역이 있음) 프로그램 목록이 빈 경우입니다.
    renderPage(reportsWith([]));
    expect(screen.getByText("등록한 프로그램이 없습니다")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "등록 화면으로" })).toHaveAttribute(
      "href",
      "#settings",
    );
    expect(screen.queryByText(/아직 점검하지 않았습니다/)).not.toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
  });

  it("등록한 프로그램을 아직 점검하지 않았으면 등록이 없다고 하지 않고 점검하라고 알린다", () => {
    // 이 장비는 점검했지만(이 장비 구역이 있음) 그 뒤에 등록한 프로그램 둘은 보고서에 줄이 없습니다.
    // 프로그램이 아닌 항목(도구)은 세지 않습니다.
    const cfg = config({
      devices: [MAC],
      thisDevice: "demo-mac",
      items: [
        itemView({ kind: "program", name: "demo-cli", device: "demo-mac" }),
        itemView({ kind: "program", name: "node", device: "demo-mac" }),
        itemView({ kind: "tool", name: "demo-tools", scope: "company" }),
      ],
    });
    renderPage(reportsWith([]), null, cfg);
    expect(
      screen.getByText(
        '등록한 프로그램 2개를 아직 점검하지 않았습니다. 위의 "지금 점검"을 누르세요',
      ),
    ).toBeInTheDocument();
    expect(screen.queryByText("등록한 프로그램이 없습니다")).not.toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "등록 화면으로" })).not.toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
  });

  it("줄이 있어도 새로 등록한 프로그램에 줄이 없으면 표 위에 점검하라고 알린다", () => {
    const cfg = config({
      devices: [MAC],
      thisDevice: "demo-mac",
      items: [
        itemView({ kind: "program", name: "node", device: "demo-mac" }),
        itemView({ kind: "program", name: "demo-cli", device: "demo-mac" }),
      ],
    });
    renderPage(reportsWith([program({ name: "node", version: "22.1.0" })]), null, cfg);
    const line = screen.getByText(
      '등록한 프로그램 1개를 아직 점검하지 않았습니다. 위의 "지금 점검"을 누르세요',
    );
    const table = screen.getByRole("table");
    expect(rowOf("node")).toBeInTheDocument();
    // 글은 표 위에 있습니다.
    expect(line.compareDocumentPosition(table) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(screen.queryByText("등록한 프로그램이 없습니다")).not.toBeInTheDocument();
  });

  it("asks to check when this device has not been checked into its report yet", () => {
    // 이 장비를 등록하거나 이름·구분을 고치거나 표시를 옮기면 지난 장비 결과가 지워져 이 장비의 구역이 없습니다.
    renderPage({
      personal: report("personal"),
      local: report("local"),
      errors: [],
    });
    expect(
      screen.getByText('이 장비를 아직 점검하지 않았습니다. 위의 "지금 점검"을 누르세요'),
    ).toBeInTheDocument();
    expect(screen.queryByText("등록한 프로그램이 없습니다")).not.toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "등록 화면으로" })).not.toBeInTheDocument();
    expect(screen.queryByText(NO_REPORTS_MESSAGE)).not.toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
  });

  it("describes the page by the registered devices", () => {
    renderPage(reportsWith([program()]));
    expect(
      screen.getByText(
        "등록한 장비에 깔린 프로그램의 버전을 확인하고 업데이트 명령을 안내합니다. 개인 서버의 탭에는 그 서버에 떠 있는 프로젝트도 보입니다. 올려도 됨인 프로그램은 올리기 단추로 올립니다. 그 밖은 안내의 명령을 그 앞에 적힌 장비의 터미널에서 칩니다.",
      ),
    ).toBeInTheDocument();
  });

  it("asks to register this device and links to the registration page", () => {
    renderPage(reportsWith([program()]), null, configOf());
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual(["이 장비"]);
    expect(screen.getByText(REGISTER_THIS_NOTE)).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "등록 화면으로" })).toHaveAttribute(
      "href",
      "#settings",
    );
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
  });

  it("says a device without an ssh alias is not read", async () => {
    const user = userEvent.setup();
    const cfg = config({
      devices: [MAC, { ...MINI, ssh: null }],
      thisDevice: "demo-mac",
      items: [itemView({ kind: "program", name: "node", device: "demo-mini" })],
    });
    // 지난 구역이 남아 있어도 별칭이 없다는 글이 먼저입니다.
    renderPage(
      sectionReports([deviceSectionFor("demo-mini", { programs: [program({ name: "node" })] })]),
      null,
      cfg,
    );
    await user.click(screen.getByRole("tab", { name: "demo-mini" }));
    expect(
      screen.getByText(
        "demo-mini 장비는 ssh 별칭이 없어 읽지 않습니다. 등록 화면의 장비 수정에서 ssh 별칭을 적으면 다음 점검부터 읽습니다.",
      ),
    ).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "등록 화면으로" })).toHaveAttribute(
      "href",
      "#settings",
    );
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
  });

  it("says a device without programs has nothing to read", async () => {
    const user = userEvent.setup();
    const cfg = config({
      devices: [MAC, MINI_SSH],
      thisDevice: "demo-mac",
      items: [
        itemView({ kind: "program", name: "node", device: "demo-mac" }),
        // 프로그램이 아닌 항목은 세지 않습니다.
        itemView({ kind: "tool", name: "demo-tools", scope: "company", device: "demo-mini" }),
      ],
    });
    const view = renderPage(sectionReports([deviceSectionFor("demo-mac")]), null, cfg);
    await user.click(screen.getByRole("tab", { name: "demo-mini" }));
    expect(screen.getByText("demo-mini 장비에 등록한 프로그램이 없습니다")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "등록 화면으로" })).toHaveAttribute(
      "href",
      "#settings",
    );
    expect(screen.queryByText(/아직 읽지 않았습니다/)).not.toBeInTheDocument();

    // 프로그램을 등록했는데 그 장비의 구역이 아직 없으면 읽지 않았다고 합니다.
    view.rerender(
      <ProgramsPage
        reports={sectionReports([deviceSectionFor("demo-mac")])}
        config={{
          ...cfg,
          items: [itemView({ kind: "program", name: "node", device: "demo-mini" })],
        }}
        error={null}
        now={NOW}
        {...ACTIONS}
      />,
    );
    expect(
      screen.getByText('demo-mini 장비를 아직 읽지 않았습니다. 위의 "지금 점검"을 누르세요'),
    ).toBeInTheDocument();
  });

  it("dims the last rows under the unreachable note with both times", async () => {
    const user = userEvent.setup();
    const cfg = config({
      devices: [MAC, { ...MINI, ssh: "demo-alias" }],
      thisDevice: "demo-mac",
      items: [itemView({ kind: "program", name: "node", device: "demo-mini" })],
    });
    const lost = (overrides: Partial<DeviceSection>) =>
      sectionReports([
        deviceSectionFor("demo-mini", {
          state: "unreachable",
          reason: "timeout",
          triedAt: "2026-11-04T11:55:00Z",
          checkedAt: "2026-11-04T09:00:00Z",
          programs: [
            program({ name: "node", version: "22.2.0", latest: "22.1.0", aheadOf: "endoflife" }),
          ],
          ...overrides,
        }),
      ]);
    const view = renderPage(lost({}), null, cfg);
    await user.click(screen.getByRole("tab", { name: /^demo-mini/ }));
    expect(
      screen.getByText(
        "마지막 점검(5분 전)에서 demo-mini 장비에 닿지 못했습니다. 시간 안에 답이 없었습니다. 아래는 3시간 전에 읽은 결과입니다.",
      ),
    ).toBeInTheDocument();
    // 별칭은 장비 이름이 아니라 설정에 적은 ssh 별칭입니다.
    expect(
      screen.getByText('터미널에서 "ssh demo-alias"이 되는지 확인하세요.'),
    ).toBeInTheDocument();
    expect(screen.getByRole("table")).toHaveClass(DIMMED);
    expect(rowOf("node")).toBeInTheDocument();
    expect(
      within(rowOf("node")).getByText("설치 버전이 endoflife.date에서 읽은 최신보다 높습니다."),
    ).toBeVisible();

    view.rerender(
      <ProgramsPage
        reports={lost({ state: "unread", reason: "no-answer" })}
        config={cfg}
        error={null}
        now={NOW}
        {...ACTIONS}
      />,
    );
    expect(
      screen.getByText(
        "마지막 점검(5분 전)에서 demo-mini 장비에 닿았지만 읽지 못했습니다. 장비에 닿았지만 점검 답을 끝까지 받지 못했습니다. 아래는 3시간 전에 읽은 결과입니다.",
      ),
    ).toBeInTheDocument();
    // 닿았지만 읽지 못했으면 ssh는 된 것입니다.
    expect(screen.queryByText(/^터미널에서 "ssh /)).not.toBeInTheDocument();
    expect(screen.getByRole("table")).toHaveClass(DIMMED);
  });

  it("says nothing was read before when an unreachable device has no rows", async () => {
    const user = userEvent.setup();
    const cfg = config({
      devices: [MAC, MINI_SSH],
      thisDevice: "demo-mac",
      items: [
        itemView({ kind: "program", name: "node", device: "demo-mac" }),
        itemView({ kind: "program", name: "node", device: "demo-mini" }),
      ],
    });
    // 읽지 못한 구역은 읽은 때와 PATH가 없고 줄도 없습니다.
    const notRead = { triedAt: "2026-11-04T11:55:00Z", checkedAt: null, shellPath: null };
    renderPage(
      sectionReports([
        deviceSectionFor("demo-mac", { state: "unread", reason: "no-shell", ...notRead }),
        deviceSectionFor("demo-mini", { state: "unreachable", reason: "no-route", ...notRead }),
      ]),
      null,
      cfg,
    );
    expect(
      screen.getByText(
        "demo-mac 장비에 닿았지만 읽지 못했습니다 (5분 전). /bin/sh를 실행하지 못했습니다. 읽어 둔 결과가 없습니다.",
      ),
    ).toBeInTheDocument();
    // 이 장비도 같은 꼴이고, ssh로 닿는 장비가 아니라 별칭 글은 없습니다.
    expect(screen.queryByText(/^터미널에서 "ssh /)).not.toBeInTheDocument();

    await user.click(screen.getByRole("tab", { name: /^demo-mini/ }));
    expect(
      screen.getByText(
        "demo-mini 장비에 닿지 못했습니다 (5분 전). 장비까지 가는 길이 없습니다. (꺼져 있거나 다른 네트워크에 있을 수 있습니다) 읽어 둔 결과가 없습니다.",
      ),
    ).toBeInTheDocument();
    expect(screen.getByText('터미널에서 "ssh demo-mini"이 되는지 확인하세요.')).toBeInTheDocument();
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
  });

  it("warns that the shell PATH could not be read above the table", async () => {
    const user = userEvent.setup();
    // 이 장비를 등록하지 않았어도 다른 장비의 탭에는 읽은 줄이 그대로 보입니다.
    const cfg = config({
      devices: [{ ...MAC, isThis: false }, MINI_SSH],
      thisDevice: null,
      items: [itemView({ kind: "program", name: "node", device: "demo-mini" })],
    });
    const withPath = (shellPath: DeviceSection["shellPath"]) =>
      sectionReports([
        deviceSectionFor("demo-mini", { shellPath, programs: [program({ name: "node" })] }),
      ]);
    const view = renderPage(withPath("failed"), null, cfg);
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual([
      "이 장비",
      "demo-mac",
      "demo-mini",
    ]);
    await user.click(screen.getByRole("tab", { name: "demo-mini" }));
    expect(screen.getByText("1시간 전에 읽었습니다.")).toBeInTheDocument();
    const warning = screen.getByText(
      "demo-mini 장비의 셸 시작 파일에서 PATH를 읽지 못했습니다. 이름만 적은 프로그램은 찾지 않았고, 경로를 적은 프로그램만 읽었습니다.",
    );
    const table = screen.getByRole("table");
    expect(warning.compareDocumentPosition(table) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(table).not.toHaveClass(DIMMED);

    view.rerender(
      <ProgramsPage
        reports={withPath("unsupported")}
        config={cfg}
        error={null}
        now={NOW}
        {...ACTIONS}
      />,
    );
    expect(
      screen.getByText(
        "demo-mini 장비의 셸에서는 PATH를 읽어 오지 못합니다. 이름만 적은 프로그램은 찾지 않았습니다. 항목의 명령에 경로를 적으세요.",
      ),
    ).toBeInTheDocument();
    expect(screen.queryByText(/셸 시작 파일에서/)).not.toBeInTheDocument();
  });

  it("says how many rows were cut", () => {
    const cut = { status: "unread", problem: "cut", version: "1.0.0", latest: "1.0.0" } as const;
    renderPage(
      sectionReports([
        deviceSectionFor("demo-mac", {
          programs: [
            program({ name: "node" }),
            program({ name: "gh", ...cut }),
            program({ name: "claude", ...cut }),
          ],
        }),
      ]),
    );
    expect(
      screen.getByText(
        "답이 중간에 끊겨 프로그램 2개를 읽지 못했습니다. 지난 값을 그대로 보입니다.",
      ),
    ).toBeInTheDocument();
    expect(screen.getByRole("table")).not.toHaveClass(DIMMED);
  });

  it("writes 방금 without 에 in the read line", () => {
    const node = [program({ name: "node" })];
    const justNow = "2026-11-04T11:59:40Z";
    const view = renderPage(
      sectionReports([
        deviceSectionFor("demo-mac", { triedAt: justNow, checkedAt: justNow, programs: node }),
      ]),
    );
    expect(screen.getByText("방금 읽었습니다.")).toBeInTheDocument();
    expect(screen.queryByText(/방금에/)).not.toBeInTheDocument();

    // 닿았지만 읽지 못한 장비의 글에서도 읽은 때가 방금이면 "에"를 뺍니다.
    view.rerender(
      <ProgramsPage
        reports={sectionReports([
          deviceSectionFor("demo-mac", {
            state: "unread",
            reason: "no-tools",
            triedAt: justNow,
            checkedAt: "2026-11-04T11:59:10Z",
            programs: node,
          }),
        ])}
        config={configOf(MAC)}
        error={null}
        now={NOW}
        {...ACTIONS}
      />,
    );
    expect(
      screen.getByText(
        "마지막 점검(방금)에서 demo-mac 장비에 닿았지만 읽지 못했습니다. 그 장비에 점검에 필요한 기본 명령(od, tr, head)이 없습니다. 아래는 방금 읽은 결과입니다.",
      ),
    ).toBeInTheDocument();
    expect(screen.queryByText(/방금에/)).not.toBeInTheDocument();
  });

  it("counts programs registered after the last read", async () => {
    const user = userEvent.setup();
    const cfg = config({
      devices: [MAC, MINI_SSH],
      thisDevice: "demo-mac",
      items: [
        itemView({ kind: "program", name: "node", device: "demo-mac" }),
        itemView({ kind: "program", name: "demo-cli", device: "demo-mac" }),
        itemView({ kind: "program", name: "demo-cli", device: "demo-mini" }),
        itemView({ kind: "program", name: "gh", device: "demo-mini" }),
      ],
    });
    renderPage(
      sectionReports([
        deviceSectionFor("demo-mac", { programs: [program({ name: "node" })] }),
        deviceSectionFor("demo-mini"),
      ]),
      null,
      cfg,
    );
    // 다른 장비의 항목은 이 장비의 수에 넣지 않습니다.
    expect(
      screen.getByText(
        '등록한 프로그램 1개를 아직 점검하지 않았습니다. 위의 "지금 점검"을 누르세요',
      ),
    ).toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "demo-mini" }));
    expect(screen.getByText("1시간 전에 읽었습니다.")).toBeInTheDocument();
    expect(
      screen.getByText(
        '등록한 프로그램 2개를 아직 점검하지 않았습니다. 위의 "지금 점검"을 누르세요',
      ),
    ).toBeInTheDocument();
    // 줄이 없으면 표 없이 읽은 때와 수만 보입니다.
    expect(screen.queryByRole("table")).not.toBeInTheDocument();
  });

  it("shows the actionable count and the reach state after a tab name", () => {
    const server = deviceView({
      name: "demo-server",
      kind: "server",
      scope: "company",
      ssh: "demo-server",
    });
    const reports = sectionReports(
      [
        deviceSectionFor("demo-mac"),
        deviceSectionFor("demo-mini", { state: "unread", reason: "no-answer" }),
        deviceSectionFor("demo-server", {
          state: "unreachable",
          reason: "timeout",
          checkedAt: null,
        }),
      ],
      [
        programFinding("eol", "node", { severity: "urgent" }),
        programFinding("outdated", "gh", {}, "demo-mini"),
        programFinding("outdated", "node", { severity: "high" }, "demo-mini"),
        programFinding("outdated", "codex", { severity: "low" }, "demo-mini"), // 낮음은 세지 않습니다.
      ],
    );
    renderPage(reports, null, configOf(MAC, { ...MINI, ssh: "demo-mini" }, server));
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual([
      "demo-mac1조치 필요 1건",
      "demo-mini2조치 필요 2건읽지 못함",
      "demo-server닿지 못함",
    ]);
    expect(screen.getByRole("tab", { name: /^demo-mini/ })).toHaveAccessibleName(/조치 필요 2건/);
    expect(screen.getByText("닿지 못함")).toHaveClass(DIMMED);
    expect(screen.getByText("읽지 못함")).not.toHaveClass(DIMMED);
  });

  it("writes the partial mark after the server name", () => {
    const home = { ...HOME, ssh: "demo-home" };
    const nas = deviceView({
      name: "demo-nas",
      kind: "server",
      scope: "personal",
      ssh: "demo-nas",
    });
    const missed = deploySection({ state: "no-permission", readAt: null });
    renderPage(
      {
        personal: report("personal", {
          devices: [
            deviceSectionFor("demo-home", { deploy: missed }),
            deviceSectionFor("demo-nas", {
              state: "unreachable",
              reason: "timeout",
              checkedAt: null,
              deploy: missed,
            }),
          ],
        }),
        local: report("local"),
        errors: [],
      },
      null,
      configOf(MAC, home, nas),
    );
    // 장비를 읽었는데 떠 있는 것만 읽지 못한 탭에 붙습니다. 닿지 못한 장비에는 닿지 못함만 붙습니다.
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual([
      "demo-mac",
      "demo-home일부 읽지 못함",
      "demo-nas닿지 못함",
    ]);
    expect(screen.getByText("일부 읽지 못함")).not.toHaveClass(DIMMED);
  });

  it("adds one line on a company server tab", async () => {
    const user = userEvent.setup();
    const server = deviceView({
      name: "demo-server",
      kind: "server",
      scope: "company",
      ssh: "demo-server",
    });
    const items = [itemView({ kind: "program", name: "node", device: "demo-server" })];
    const reports = sectionReports([
      deviceSectionFor("demo-server", { programs: [program({ name: "node" })] }),
    ]);
    const line = "회사 서버에 떠 있는 것은 아직 읽지 않습니다. 프로그램만 읽습니다.";
    renderPage(reports, null, config({ devices: [MAC, server], thisDevice: "demo-mac", items }));
    await user.click(screen.getByRole("tab", { name: "demo-server" }));
    expect(
      screen.getByText(line).compareDocumentPosition(rowOf("node")) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).not.toBe(0);
    expect(screen.queryByRole("region", { name: "떠 있는 프로젝트" })).not.toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "프로그램" })).not.toBeInTheDocument();
    cleanup();

    // 한 줄은 지금의 탭 내용이 무엇을 그리든(여기서는 ssh 별칭이 없다는 글) 그 위에 놓입니다.
    renderPage(
      reports,
      null,
      config({ devices: [MAC, { ...server, ssh: null }], thisDevice: "demo-mac", items }),
    );
    await user.click(screen.getByRole("tab", { name: "demo-server" }));
    expect(
      screen
        .getByText(line)
        .compareDocumentPosition(screen.getByText(/ssh 별칭이 없어 읽지 않습니다/)) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).not.toBe(0);
    cleanup();

    // 이 장비인 회사 서버도 회사 서버의 한 줄이고, 이 장비인 개인 서버의 한 줄은 없습니다.
    renderPage(reports, null, configOf({ ...server, isThis: true }));
    expect(screen.getByText(line)).toBeInTheDocument();
    expect(
      screen.queryByText("system-ops를 켠 장비에 떠 있는 것은 읽지 않습니다. 프로그램만 읽습니다."),
    ).not.toBeInTheDocument();
  });

  it("adds one line on this device when it is a personal server", () => {
    const home = { ...HOME, isThis: true };
    renderPage(
      {
        personal: report("personal", {
          devices: [deviceSectionFor("demo-home", { programs: [program({ name: "node" })] })],
        }),
        local: report("local"),
        errors: [],
      },
      null,
      configOf(home),
    );
    // 이 장비의 탭이 첫 탭이라 바로 보입니다. 떠 있는 것의 묶음은 그리지 않습니다.
    const line = screen.getByText(
      "system-ops를 켠 장비에 떠 있는 것은 읽지 않습니다. 프로그램만 읽습니다.",
    );
    expect(line.compareDocumentPosition(rowOf("node")) & Node.DOCUMENT_POSITION_FOLLOWING).not.toBe(
      0,
    );
    expect(screen.queryByRole("region", { name: "떠 있는 프로젝트" })).not.toBeInTheDocument();
  });

  it("draws a personal server on a company server's ssh alias like a company server tab", async () => {
    const user = userEvent.setup();
    const legacy = deviceView({
      name: "demo-legacy",
      kind: "server",
      scope: "company",
      ssh: "demo-home",
    });
    const home = { ...HOME, ssh: "demo-home", companyOnAlias: ["demo-legacy"] };
    const items = [itemView({ kind: "program", name: "node", device: "demo-home" })];
    // 별칭을 고치기 전의 보고서라 떠 있는 것의 칸(프로젝트 demo-blog와 컨테이너)이 남아 있습니다.
    const reports: ReportsResponse = {
      personal: report("personal", {
        devices: [
          deviceSectionFor("demo-home", {
            programs: [program({ name: "node" })],
            deploy: deploySection(),
          }),
        ],
      }),
      local: report("local"),
      errors: [],
    };
    const line =
      "이 서버의 ssh 별칭이 회사 서버 demo-legacy의 것과 같아 떠 있는 것은 읽지 않습니다. 프로그램만 읽습니다. 등록 화면의 장비 수정에서 ssh 별칭을 고치면 다음 점검부터 읽습니다.";
    renderPage(
      reports,
      null,
      config({ devices: [MAC, legacy, home], thisDevice: "demo-mac", items }),
    );
    await user.click(screen.getByRole("tab", { name: /^demo-home/ }));
    expect(
      screen.getByText(line).compareDocumentPosition(rowOf("node")) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).not.toBe(0);
    expect(screen.queryByRole("region", { name: "떠 있는 프로젝트" })).not.toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "등록하지 않은 것" })).not.toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "프로그램" })).not.toBeInTheDocument();
    expect(screen.queryByText(/demo-blog/)).not.toBeInTheDocument();
    expect(screen.queryByText(/이 서버에 떠 있/)).not.toBeInTheDocument();
    cleanup();

    // 같은 별칭의 회사 서버가 없으면 지금처럼 서버 탭의 묶음으로 그리고 한 줄은 없습니다.
    renderPage(
      reports,
      null,
      config({
        devices: [MAC, legacy, { ...home, companyOnAlias: [] }],
        thisDevice: "demo-mac",
        items,
      }),
    );
    await user.click(screen.getByRole("tab", { name: /^demo-home/ }));
    expect(screen.getByRole("region", { name: "떠 있는 프로젝트" })).toBeInTheDocument();
    expect(screen.getByRole("region", { name: "등록하지 않은 것" })).toBeInTheDocument();
    expect(screen.queryByText(line)).not.toBeInTheDocument();
  });

  it("the device tab draws the update button in the opinion line", async () => {
    const user = userEvent.setup();
    const claude = program({
      name: "claude",
      status: "behind",
      version: "2.1.97",
      latest: "2.1.98",
      updatable: { ok: true },
    });
    const items = [itemView({ name: "claude", device: "demo-mac", update: "allow" })];
    renderPage(
      reportsWith([claude], [programFinding("outdated", "claude")]),
      null,
      config({ devices: [MAC], thisDevice: "demo-mac", items }),
    );
    await user.click(within(rowOf("claude")).getByRole("button", { name: "claude 올리기" }));
    const dialog = within(screen.getByRole("dialog", { name: "프로그램 올리기" }));
    // 종류·구분·이 장비인지는 설정의 장비(MAC: 개발 PC, 회사, 이 장비)에서 읽습니다.
    expect(dialog.getByText("demo-mac(개발 PC · 회사)의 claude를 올립니다.")).toBeInTheDocument();
    expect(
      dialog.getByText("이 장비에서 바로 올립니다. 몇 분 걸릴 수 있습니다."),
    ).toBeInTheDocument();
  });

  // 위의 "draws a personal server on a company server's ssh alias like a company server tab"과 같은 장비 셋을 씁니다.
  it("a server on a company alias draws no update button", async () => {
    const user = userEvent.setup();
    const legacy = deviceView({
      name: "demo-legacy",
      kind: "server",
      scope: "company",
      ssh: "demo-home",
    });
    const home = { ...HOME, ssh: "demo-home", companyOnAlias: ["demo-legacy"] };
    const node = program({
      name: "node",
      status: "behind",
      version: "22.1.0",
      latest: "22.2.0",
      updatable: { ok: false, why: "company-alias" },
    });
    const reports: ReportsResponse = {
      personal: report("personal", {
        devices: [deviceSectionFor("demo-home", { programs: [node] })],
        findings: [programFinding("outdated", "node", { scope: "personal" }, "demo-home")],
      }),
      local: report("local"),
      errors: [],
    };
    const items = [itemView({ name: "node", device: "demo-home", update: "allow" })];
    renderPage(
      reports,
      null,
      config({ devices: [MAC, legacy, home], thisDevice: "demo-mac", items }),
    );
    await user.click(screen.getByRole("tab", { name: /^demo-home/ }));
    expect(
      within(rowOf("node")).getByText(
        "자동 업데이트 (올려도 됨) · 회사 서버와 ssh 별칭이 같아 system-ops가 올리지 않습니다",
      ),
    ).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "node 올리기" })).not.toBeInTheDocument();
  });

  it("keeps the company server's line and this device's line when the alias is shared", async () => {
    const user = userEvent.setup();
    const reports = sectionReports([
      deviceSectionFor("demo-server", { programs: [program({ name: "node" })] }),
    ]);
    const items = [itemView({ kind: "program", name: "node", device: "demo-server" })];
    const aliasLine = /^이 서버의 ssh 별칭이 회사 서버/;
    // 별칭이 같은 회사 서버 둘의 한쪽입니다. 회사 서버는 무엇이 같든 회사 서버의 한 줄입니다.
    const server = deviceView({
      name: "demo-server",
      kind: "server",
      scope: "company",
      ssh: "demo-shared",
      companyOnAlias: ["demo-old"],
    });
    renderPage(reports, null, config({ devices: [MAC, server], thisDevice: "demo-mac", items }));
    await user.click(screen.getByRole("tab", { name: "demo-server" }));
    expect(
      screen.getByText("회사 서버에 떠 있는 것은 아직 읽지 않습니다. 프로그램만 읽습니다."),
    ).toBeInTheDocument();
    expect(screen.queryByText(aliasLine)).not.toBeInTheDocument();
    cleanup();

    // 이 장비인 개인 서버는 적힌 별칭이 회사 서버의 것과 같아도 이 장비의 한 줄입니다.
    const home = { ...HOME, isThis: true, ssh: "demo-shared", companyOnAlias: ["demo-server"] };
    renderPage(
      {
        personal: report("personal", {
          devices: [deviceSectionFor("demo-home", { programs: [program({ name: "node" })] })],
        }),
        local: report("local"),
        errors: [],
      },
      null,
      configOf(home),
    );
    expect(
      screen.getByText("system-ops를 켠 장비에 떠 있는 것은 읽지 않습니다. 프로그램만 읽습니다."),
    ).toBeInTheDocument();
    expect(screen.queryByText(aliasLine)).not.toBeInTheDocument();
  });

  it("puts the alias line above the note that a server on a company server's alias has no programs", async () => {
    const user = userEvent.setup();
    const home = { ...HOME, ssh: "demo-home", companyOnAlias: ["demo-legacy"] };
    renderPage(
      sectionReports([deviceSectionFor("demo-mac")]),
      null,
      config({ devices: [MAC, home], thisDevice: "demo-mac" }),
    );
    await user.click(screen.getByRole("tab", { name: /^demo-home/ }));
    expect(
      screen
        .getByText(
          "이 서버의 ssh 별칭이 회사 서버 demo-legacy의 것과 같아 떠 있는 것은 읽지 않습니다. 프로그램만 읽습니다. 등록 화면의 장비 수정에서 ssh 별칭을 고치면 다음 점검부터 읽습니다.",
        )
        .compareDocumentPosition(screen.getByText("demo-home 장비에 등록한 프로그램이 없습니다")) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).not.toBe(0);
    expect(screen.queryByRole("region", { name: "프로그램" })).not.toBeInTheDocument();
  });

  it("leaves a pc tab as it was", async () => {
    const user = userEvent.setup();
    renderPage(reportsWith([program({ name: "node" })]), null, configOf(MAC, MINI_SSH));
    expect(rowOf("node")).toBeInTheDocument();
    expect(screen.queryByText(/떠 있는 것은/)).not.toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "demo-mini" }));
    expect(screen.getByText("demo-mini 장비에 등록한 프로그램이 없습니다")).toBeInTheDocument();
    expect(screen.queryByText(/떠 있는 것은/)).not.toBeInTheDocument();
  });

  it("leaves both pages empty when the config could not be loaded", () => {
    const { container } = renderPage(reportsWith([program()]), null, null);
    expect(container).toBeEmptyDOMElement();
  });

  it("falls back to the first tab when the chosen tab disappears", async () => {
    const user = userEvent.setup();
    const reports = reportsWith([program({ name: "node" })]);
    const view = renderPage(reports, null, configOf(MAC, MINI, HOME));
    await user.click(screen.getByRole("tab", { name: "demo-home" }));
    expect(screen.getByRole("tab", { name: "demo-home" })).toHaveAttribute("aria-selected", "true");
    view.rerender(
      <ProgramsPage
        reports={reports}
        config={configOf(MAC, MINI)}
        error={null}
        now={NOW}
        {...ACTIONS}
      />,
    );
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual(["demo-mac", "demo-mini"]);
    expect(screen.getByRole("tab", { name: "demo-mac" })).toHaveAttribute("aria-selected", "true");
    expect(within(rowOf("node")).getByText("최신")).toBeInTheDocument();
  });

  it("no longer mentions the device registration stage", async () => {
    const user = userEvent.setup();
    const reports = reportsWith([program()]);
    renderPage(reports, null, configOf(MAC, MINI, HOME));
    for (const tab of screen.getAllByRole("tab")) {
      await user.click(tab);
      expect(screen.queryByText(/장비 등록 단계/)).not.toBeInTheDocument();
    }
    cleanup();
    renderPage(reports, null, configOf());
    expect(screen.queryByText(/장비 등록 단계/)).not.toBeInTheDocument();
  });

  it("shows the device tabs and the empty state without reports, the register note instead when this device is not registered, and no empty state under a load error", () => {
    const { unmount } = renderPage({ personal: null, local: null, errors: [] });
    expect(screen.getByText(NO_REPORTS_MESSAGE)).toBeInTheDocument();
    // 보고서가 없어도 탭은 설정의 장비대로 보입니다.
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual(["demo-mac"]);
    unmount();

    // 이 장비를 등록하지 않았으면 첫 탭이 등록하라는 글이고, 보고서가 없다는 글보다 먼저입니다.
    const unregistered = renderPage(
      { personal: null, local: null, errors: [] },
      null,
      configOf(HOME),
    );
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual(["이 장비", "demo-home"]);
    expect(screen.getByText(REGISTER_THIS_NOTE)).toBeInTheDocument();
    expect(screen.queryByText(NO_REPORTS_MESSAGE)).not.toBeInTheDocument();
    unregistered.unmount();

    const failed = renderPage({ personal: null, local: null, errors: [] }, "서버 오류");
    expect(screen.queryByText(NO_REPORTS_MESSAGE)).not.toBeInTheDocument();
    failed.unmount();

    renderPage({
      personal: null,
      local: null,
      errors: ["local.json을 읽지 못했습니다"],
    });
    expect(screen.queryByText(NO_REPORTS_MESSAGE)).not.toBeInTheDocument();
  });
});

describe("update log group", () => {
  it("shows the update log under the program table of a device tab", () => {
    const section = deviceSectionFor("demo-mac", {
      programs: [program({ name: "claude" })],
      updateLog: updateLog({ records: [updateRecord()] }),
    });
    renderPage(sectionReports([section]));
    const group = screen.getByRole("region", { name: "업데이트 기록" });
    expect(within(group).getByText("2.1.97 → 2.1.98")).toBeInTheDocument();
    expect(within(group).getByText("올려도 됨")).toBeInTheDocument();
    const [table] = screen.getAllByRole("table");
    expect(table.compareDocumentPosition(group) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    cleanup();
    // 칸이 없는 구역(옛 보고서, 묻지 않은 장비)에는 묶음이 없습니다.
    renderPage(reportsWith([program({ name: "claude" })]));
    expect(screen.getByRole("table")).toBeInTheDocument();
    expect(rowOf("claude")).toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "업데이트 기록" })).not.toBeInTheDocument();
  });

  it("shows the kept update log dimmed under the table of a device that was not reached", () => {
    const section = deviceSectionFor("demo-mac", {
      state: "unreachable",
      reason: "timeout",
      programs: [program({ name: "claude" })],
      updateLog: updateLog({ state: "unread", records: [updateRecord()] }),
    });
    renderPage(sectionReports([section]));
    const group = screen.getByRole("region", { name: "업데이트 기록" });
    expect(within(group).getByText("2.1.97 → 2.1.98")).toBeInTheDocument();
    expect(within(group).getByRole("table")).toHaveClass(DIMMED);
    const [table] = screen.getAllByRole("table");
    expect(within(table).getByText("claude")).toBeInTheDocument();
    expect(table.compareDocumentPosition(group) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
  });
});
