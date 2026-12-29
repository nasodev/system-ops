import { describe, expect, it } from "vitest";
import {
  botRecord,
  deploySection,
  deviceSection,
  deviceView,
  finding,
  itemView,
  program,
  projectView,
  report,
  updateLog,
  updateRecord,
} from "../test/fixtures";
import type {
  AheadOf,
  BotMark,
  BotRecord,
  DeploySection,
  DeployState,
  DeviceSection,
  Finding,
  InstallKind,
  ItemView,
  NoUpdateReason,
  OrderWhy,
  ProgramVersion,
  ProgramVuln,
  ProjectView,
  ReportsResponse,
  Severity,
  UpdateRecord,
  UpdateResult,
  UpdateRoute,
} from "../types";
import {
  PROBLEM_TEXT,
  REASON_TEXT,
  UPDATES_UNREAD_MESSAGE,
  guidePlace,
  hasKeptProgramRows,
  installText,
  lastUpdateLine,
  opinionLine,
  orderLine,
  programNote,
  programRemark,
  programRows,
  programStatusLabel,
  tabMark,
  timeAgoAt,
  updateFailureText,
  updateLogLook,
  updateResultText,
  updateTime,
  vulnLine,
  type ProgramRow,
} from "./programs";

const NOW = new Date("2026-11-04T12:00:00Z");

// 떠 있는 것의 결과입니다. id는 deploy.<규칙>:<서버>/<path>, host는 그 서버, project는 path의 첫 조각입니다.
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

// demo-home에 떠 있다고 적은 개인 프로젝트입니다.
function deployedHere(name: string, overrides: Partial<ProjectView> = {}): ProjectView {
  return projectView({
    name,
    deployed: "demo-home",
    remote: `git@example.com:demo/${name}.git`,
    ...overrides,
  });
}

describe("programs", () => {
  it("gives one sentence for every reason", () => {
    expect(REASON_TEXT).toEqual({
      timeout: "시간 안에 답이 없었습니다.",
      "no-host": "ssh 별칭으로 장비를 찾지 못했습니다.",
      refused: "장비가 연결을 받지 않았습니다.",
      "no-route": "장비까지 가는 길이 없습니다. (꺼져 있거나 다른 네트워크에 있을 수 있습니다)",
      "host-key": "ssh가 그 장비의 호스트 키를 확인하지 못했습니다.",
      auth: "ssh 인증에 실패했습니다.",
      closed: "연결이 중간에 끊겼습니다.",
      "no-ssh": "system-ops를 켠 장비에 ssh 명령이 없습니다.",
      "bad-name": "ssh 별칭에 쓸 수 없는 글자가 있습니다.",
      other: "ssh가 실패했습니다.",
      "no-answer": "장비에 닿았지만 점검 답을 끝까지 받지 못했습니다.",
      "no-tools": "그 장비에 점검에 필요한 기본 명령(od, tr, head)이 없습니다.",
      "no-shell": "/bin/sh를 실행하지 못했습니다.",
    });
  });

  it("gives one line for every problem", () => {
    expect(PROBLEM_TEXT).toEqual({
      "bad-command": "항목의 명령을 쓸 수 없습니다. 프로그램 이름이나 경로 하나만 적으세요",
      "no-path": "PATH를 읽지 못해 찾지 않았습니다",
      "no-access": "적어 둔 경로를 볼 권한이 없습니다",
      "not-executable": "파일은 있지만 실행할 수 없습니다",
      timeout: "버전을 묻는 명령이 10초 안에 끝나지 않아 멈췄습니다",
      "not-started": "프로그램을 시작하지 못했습니다",
      failed: "버전을 묻는 명령이 실패했습니다",
      "no-version": "답에서 버전을 찾지 못했습니다",
      cut: "장비의 답이 중간에 끊겼습니다",
    });
  });

  it("labels every install kind and says 알 수 없음 otherwise", () => {
    const text = (kind: InstallKind, detail: string | null = null) => installText({ kind, detail });
    expect(text("brew-formula", "gh")).toBe("Homebrew (gh)");
    expect(text("brew-cask", "demo-cask")).toBe("Homebrew cask (demo-cask)");
    expect(text("claude-npm-local")).toBe("Claude 예전 설치 (npm)");
    expect(text("claude-native", "2.1.3")).toBe("Claude 설치 프로그램");
    expect(text("codex-standalone", "0.9.0")).toBe("Codex 설치 프로그램");
    expect(text("npm-global", "@demo/cli")).toBe("npm 전역 (@demo/cli)");
    expect(text("nvm", "22.1.0")).toBe("nvm");
    expect(text("pyenv", "3.13.3")).toBe("pyenv (3.13.3)");
    expect(text("pyenv")).toBe("pyenv를 거쳐 실행");
    expect(text("rustup")).toBe("rustup");
    expect(text("cargo")).toBe("cargo install");
    expect(text("app", "Demo Desktop")).toBe("앱 (Demo Desktop)");
    expect(text("snap")).toBe("snap");
    expect(text("system")).toBe("macOS에 들어 있음");
    expect(text("package")).toBe("시스템 패키지 (apt 등)");
    expect(text("plain-file")).toBe("직접 둔 파일");
    expect(text("unknown")).toBe("알 수 없음");
    // detail이 들어가는 꼴에서 detail이 없으면 괄호째 뺍니다.
    expect([text("brew-formula"), text("brew-cask"), text("npm-global"), text("app")]).toEqual([
      "Homebrew",
      "Homebrew cask",
      "npm 전역",
      "앱",
    ]);
    expect(installText(null)).toBe("—");
    // 새 판의 보고서가 이 화면이 모르는 낱말을 보내도 깨지지 않습니다.
    expect(installText({ kind: "demo-new-kind" as InstallKind, detail: null })).toBe("알 수 없음");
  });

  it("writes 방금 without 에", () => {
    expect(timeAgoAt("2026-11-04T11:59:30Z", NOW)).toBe("방금");
    // 시계가 어긋나 앞선 시각도 방금입니다.
    expect(timeAgoAt("2026-11-04T12:00:30Z", NOW)).toBe("방금");
    expect(timeAgoAt("2026-11-04T11:57:00Z", NOW)).toBe("3분 전에");
    expect(timeAgoAt("2026-11-04T09:00:00Z", NOW)).toBe("3시간 전에");
  });

  it("says the latest was missed only on an unknown row with the field", () => {
    const missed = program({ status: "unknown", latest: null, latestMissed: true });
    expect(programStatusLabel(missed)).toBe("최신 못 읽음");
    expect(programRemark(missed)).toBe(
      "최신을 읽는 곳은 있지만 이번 점검에서 최신을 얻지 못했습니다. 조회가 실패했다면 위쪽의 조회 줄과 경고에 까닭이 보입니다.",
    );
    // 칸이 없는 줄(읽는 곳이 없는 줄, 고치기 전의 보고서)은 지금 그대로입니다.
    const plain = program({ status: "unknown", latest: null });
    expect(programStatusLabel(plain)).toBe("최신 확인 안 함");
    expect(programRemark(plain)).toBeNull();
    expect("latestMissed" in plain).toBe(false);
    // 손으로 고친 보고서처럼 다른 상태에 칸이 와도 상태대로 보입니다.
    const odd = program({ status: "latest", latestMissed: true });
    expect(programStatusLabel(odd)).toBe("최신");
    expect(programRemark(odd)).toBeNull();
  });

  it("keeps program rows only with a checked time and at least one row", () => {
    const row: ProgramRow = {
      name: "node",
      version: "22.1.0",
      latest: null,
      status: "unknown",
      statusLabel: "최신 확인 안 함",
      suggestion: null,
      installText: "—",
      note: null,
      details: [],
      remark: null,
      vuln: null,
      vulnMissed: false,
      opinionLine: null,
      orderLine: null,
      lastUpdate: null,
      lastUpdateDimmed: false,
      guidePlace: null,
      update: null,
    };
    const checked = deviceSection({ checkedAt: "2026-11-04T11:57:00Z" });
    expect([
      hasKeptProgramRows(deviceSection({ checkedAt: null }), [row]),
      hasKeptProgramRows(checked, []),
      hasKeptProgramRows(checked, [row]),
    ]).toEqual([false, false, true]);
  });

  it("joins the parts under an unread name and leaves out the missing ones", () => {
    const unread = program({
      name: "claude",
      status: "unread",
      problem: "failed",
      version: "2.1.3",
      latest: "2.1.5",
      readAt: "2026-11-04T09:00:00Z",
      file: "~/.local/bin/claude",
      real: null,
      install: null,
      others: [],
    });
    const note = (overrides: Partial<ProgramVersion>) =>
      programNote({ ...unread, ...overrides }, undefined, NOW);
    expect(note({})).toBe(
      "~/.local/bin/claude · 버전을 묻는 명령이 실패했습니다 · 지난 값 2.1.3 (3시간 전)",
    );
    expect(note({ readAt: null })).toBe(
      "~/.local/bin/claude · 버전을 묻는 명령이 실패했습니다 · 지난 값 2.1.3",
    );
    expect(note({ version: null })).toBe("~/.local/bin/claude · 버전을 묻는 명령이 실패했습니다");
    expect(note({ file: null, problem: null })).toBe("지난 값 2.1.3 (3시간 전)");
    expect(note({ file: null, problem: null, version: null })).toBeNull();
  });

  it("says when support ended and the newest supported version", () => {
    const ended = (on: string | null, newest: string | null) =>
      programRemark(program({ status: "eol", ended: { cycle: "27", on, newest } }));
    expect(ended("2025-05-03", "29.10.1")).toBe(
      "27.x는 2025-05-03에 지원이 끝났습니다. 지원 중인 가장 새 버전은 29.10.1입니다.",
    );
    expect(ended(null, "29.10.1")).toBe(
      "27.x는 지원이 끝났습니다. 지원 중인 가장 새 버전은 29.10.1입니다.",
    );
    expect(ended("2025-05-03", null)).toBe("27.x는 2025-05-03에 지원이 끝났습니다.");
    expect(ended(null, null)).toBe("27.x는 지원이 끝났습니다.");
    expect(programRemark(program({ ended: { cycle: "3.9", on: null, newest: null } }))).toBe(
      "3.9.x는 지원이 끝났습니다.",
    );
  });

  it("says where the latest that the install is ahead of was read", () => {
    const ahead = (aheadOf: AheadOf) => programRemark(program({ status: "latest", aheadOf }));
    expect(ahead("npm")).toBe("설치 버전이 npm에서 읽은 최신보다 높습니다.");
    expect(ahead("github")).toBe("설치 버전이 GitHub 릴리스에서 읽은 최신보다 높습니다.");
    expect(ahead("endoflife")).toBe("설치 버전이 endoflife.date에서 읽은 최신보다 높습니다.");
    expect(ahead("item")).toBe("설치 버전이 항목에 적은 곳에서 읽은 최신보다 높습니다.");
    // 모르는 낱말에는 글이 없습니다. 제 열쇠만 봅니다.
    for (const word of ["demo", "constructor", "toString", ""]) {
      expect(ahead(word as AheadOf)).toBeNull();
    }
  });

  it("has no remark without the fields and shows one line when both arrive", () => {
    expect(programRemark(program())).toBeNull();
    // 칸이 없으면 상태나 버전을 견주지 않습니다.
    expect(
      programRemark(program({ status: "eol", version: "27.5.1", latest: "27.5.1" })),
    ).toBeNull();
    expect(
      programRemark(program({ status: "latest", version: "9.0.0", latest: "1.0.0" })),
    ).toBeNull();
    // 손으로 고친 보고서처럼 둘이 함께 오면 지원이 끝났다는 글 하나만 보입니다.
    expect(
      programRemark(
        program({ status: "eol", ended: { cycle: "27", on: null, newest: null }, aheadOf: "npm" }),
      ),
    ).toBe("27.x는 지원이 끝났습니다.");
  });

  it("keeps the two fields absent rather than null", () => {
    const row = program();
    expect("ended" in row).toBe(false);
    expect("aheadOf" in row).toBe(false);
    // 값이 없으면 칸이 없습니다. null은 타입에 없고(아래 두 줄을 tsc가 봅니다), 그래도 null이 오면 없는 칸으로 봅니다.
    // @ts-expect-error ended에 null을 넣을 수 없습니다.
    expect(programRemark({ ...row, ended: null })).toBeNull();
    // @ts-expect-error aheadOf에 null을 넣을 수 없습니다.
    expect(programRemark({ ...row, aheadOf: null })).toBeNull();
  });

  it("counts only the device's actionable program results for its tab", () => {
    const mini = deviceView({ name: "demo-mini", kind: "pc", scope: "company", ssh: "demo-mini" });
    const result = (host: string, name: string, severity: Severity) =>
      finding({
        id: `program.outdated:${host}/${name}`,
        menu: "program",
        project: null,
        host,
        severity,
      });
    const section: DeviceSection = {
      name: "demo-mini",
      state: "unreachable",
      reason: "timeout",
      triedAt: "2026-11-04T11:55:00Z",
      checkedAt: "2026-11-04T09:00:00Z",
      shellPath: "ok",
      programs: [program({ name: "node" })],
    };
    const reports: ReportsResponse = {
      personal: null,
      local: report("local", {
        devices: [section],
        findings: [
          result("demo-mini", "node", "high"),
          result("demo-mini", "gh", "medium"),
          result("demo-mini", "codex", "low"),
          result("demo-mac", "node", "urgent"),
          finding({ menu: "plugin", host: "demo-mini", severity: "urgent" }),
        ],
      }),
      errors: [],
    };
    // 닿지 못한 장비의 지난 결과도 셉니다. 낮음, 다른 장비, 플러그인 결과는 세지 않습니다.
    expect(tabMark(reports, mini, [])).toEqual({
      count: 2,
      highest: "high",
      reach: "unreachable",
      partial: false,
    });
    expect(tabMark(reports, { ...mini, name: "demo-server" }, [])).toEqual({
      count: 0,
      highest: null,
      reach: null,
      partial: false,
    });
    // 개인 장비는 개인 보고서만 봅니다.
    expect(tabMark(reports, { ...mini, scope: "personal" }, [])).toEqual({
      count: 0,
      highest: null,
      reach: null,
      partial: false,
    });
  });

  it("counts the deploy findings of the server with its program findings", () => {
    const home = deviceView({
      name: "demo-home",
      kind: "server",
      scope: "personal",
      ssh: "demo-home",
    });
    const reports: ReportsResponse = {
      personal: report("personal", {
        findings: [
          finding({
            id: "program.outdated:demo-home/node",
            menu: "program",
            category: "version",
            project: null,
            host: "demo-home",
          }),
          deployFinding("mismatch", "demo-blog"),
          deployFinding("gone", "demo-wiki", {}, "demo-nas"),
        ],
      }),
      local: null,
      errors: [],
    };
    // 떠 있는 것의 결과도 menu가 program이고 host가 그 서버라 같은 수에 듭니다. 다른 서버의 것은 세지 않습니다.
    expect(tabMark(reports, home, [])).toEqual({
      count: 2,
      highest: "medium",
      reach: null,
      partial: false,
    });
    expect(tabMark(reports, { ...home, name: "demo-nas", ssh: "demo-nas" }, [])).toEqual({
      count: 1,
      highest: "medium",
      reach: null,
      partial: false,
    });
  });

  it("marks a server whose deploy alone was not read", () => {
    const home = deviceView({
      name: "demo-home",
      kind: "server",
      scope: "personal",
      ssh: "demo-home",
    });
    const reportsWith = (deploy: DeploySection | undefined): ReportsResponse => ({
      personal: report("personal", { devices: [deviceSection({ name: "demo-home", deploy })] }),
      local: null,
      errors: [],
    });
    expect(
      tabMark(reportsWith(deploySection({ state: "no-permission", readAt: null })), home, []),
    ).toEqual({ count: 0, highest: null, reach: null, partial: true });
    // 읽지 못한 것(지난 값이 있어도, 받아 주는 낱말, 표에 없는 낱말, read인데 readAt이 없는 맞지 않는 값)은 붙이고,
    // 다 읽었거나 deploy 칸이 없으면 붙이지 않습니다.
    const cases: [DeploySection | undefined, boolean][] = [
      [deploySection({ state: "timeout", readAt: "2026-12-10T01:00:13Z" }), true],
      [deploySection({ state: "unknown", readAt: null }), true],
      [deploySection({ state: "demo-new" as DeployState, readAt: null }), true],
      [deploySection({ state: "read", readAt: null }), true],
      [deploySection(), false],
      [undefined, false],
    ];
    for (const [deploy, partial] of cases) {
      expect(tabMark(reportsWith(deploy), home, []).partial, String(deploy?.state)).toBe(partial);
    }
  });

  it("stays quiet for a server without docker and nothing to link", () => {
    const home = deviceView({
      name: "demo-home",
      kind: "server",
      scope: "personal",
      ssh: "demo-home",
    });
    const noDocker = (readAt: string | null): ReportsResponse => ({
      personal: report("personal", {
        devices: [
          deviceSection({
            name: "demo-home",
            deploy: deploySection({ state: "no-docker", readAt }),
          }),
        ],
      }),
      local: null,
      errors: [],
    });
    // 이을 프로젝트가 없으면 붙이지 않습니다: 없음, 막힌 것만, 구분이 다른 것만, 다른 서버의 것만, 떠 있는 곳을 적지 않은 것만.
    const nothingToLink: ProjectView[][] = [
      [],
      [deployedHere("demo-old", { blocked: "demo-reason" })],
      [deployedHere("demo-work", { scope: "company" })],
      [deployedHere("demo-blog", { deployed: "demo-nas" })],
      [projectView({ name: "demo-blog" })],
    ];
    for (const projects of nothingToLink) {
      expect(tabMark(noDocker(null), home, projects).partial).toBe(false);
    }
    // 이을 프로젝트가 하나라도 있거나 떠 있는 것을 읽은 적이 있으면 붙입니다.
    expect(
      tabMark(noDocker(null), home, [
        deployedHere("demo-old", { blocked: "demo-reason" }),
        deployedHere("demo-blog"),
      ]).partial,
    ).toBe(true);
    expect(tabMark(noDocker("2026-12-10T01:00:13Z"), home, []).partial).toBe(true);
  });

  it("never marks partial on a device that was not read", () => {
    const home = deviceView({
      name: "demo-home",
      kind: "server",
      scope: "personal",
      ssh: "demo-home",
    });
    const lost = (section: Partial<DeviceSection>): ReportsResponse => ({
      personal: report("personal", {
        devices: [
          deviceSection({
            name: "demo-home",
            checkedAt: null,
            deploy: deploySection({ state: "timeout", readAt: null }),
            ...section,
          }),
        ],
      }),
      local: null,
      errors: [],
    });
    expect(
      tabMark(lost({ state: "unreachable", reason: "timeout" }), home, [deployedHere("demo-blog")]),
    ).toEqual({ count: 0, highest: null, reach: "unreachable", partial: false });
    expect(
      tabMark(lost({ state: "unread", reason: "no-answer" }), home, [deployedHere("demo-blog")]),
    ).toEqual({ count: 0, highest: null, reach: "unread", partial: false });
  });
});

describe("update column", () => {
  const MINI = deviceView({ name: "demo-mini", kind: "pc", scope: "company", ssh: "demo-mini" });
  const CMD = "system-ops update program 'claude' --device 'demo-mini'";
  const ALLOW = itemView({ name: "claude", device: "demo-mini", update: "allow" });
  const AT = new Date(2026, 11, 16, 21, 40).toISOString();
  const WHEN = "12월 16일 21:40";
  // 이 묶음의 기록보다 뒤입니다. 마지막 올리기는 화면을 보는 때보다 뒤로 적힌 것을 세지 않습니다.
  const NOW = new Date(2026, 11, 17, 12, 0);
  // 회사 보고서(local.json)에 구역과 결과를 담습니다. MINI는 회사 장비입니다.
  const reportsOf = (devices: DeviceSection[], findings: Finding[] = []): ReportsResponse => ({
    personal: null,
    local: report("local", { devices, findings }),
    errors: [],
  });
  const result = (rule: string, name: string, overrides: Partial<Finding> = {}) =>
    finding({
      id: `program.${rule}:demo-mini/${name}`,
      menu: "program",
      project: null,
      host: "demo-mini",
      ...overrides,
    });
  const withLog = (records: UpdateRecord[]) =>
    deviceSection({ name: "demo-mini", updateLog: updateLog({ records }) });

  it("orderLine says what waits for the worker bot, why and since when", () => {
    const at = new Date(2027, 0, 5, 7, 10).toISOString();
    const waiting = (why: OrderWhy) =>
      itemView({ name: "claude", device: "demo-mini", order: { to: "1.2.4", why, at } });
    expect(orderLine(waiting("urgent"))).toBe("처리 봇에게 넘김: 1.2.4 · 급함 · 1월 5일 07:10");
    expect(orderLine(waiting("settled"))).toBe(
      "처리 봇에게 넘김: 1.2.4 · 3일이 지남 · 1월 5일 07:10",
    );
    // 이 화면이 모르는 낱말이면 그 마디를 뺍니다. 물려받은 열쇠도 낱말이 아닙니다.
    for (const why of ["later", "constructor"]) {
      expect(orderLine(waiting(why as OrderWhy))).toBe("처리 봇에게 넘김: 1.2.4 · 1월 5일 07:10");
    }
    expect(orderLine(itemView({ name: "claude", device: "demo-mini" }))).toBeNull();
    expect(orderLine(undefined)).toBeNull();
    // 표의 줄은 그 장비의 같은 이름 항목의 것을 싣습니다.
    const reports: ReportsResponse = {
      personal: null,
      local: report("local", {
        devices: [deviceSection({ name: "demo-mini", programs: [program({ name: "claude" })] })],
      }),
      errors: [],
    };
    expect(programRows(reports, MINI, [waiting("urgent")], NOW)?.[0]?.orderLine).toBe(
      "처리 봇에게 넘김: 1.2.4 · 급함 · 1월 5일 07:10",
    );
  });

  it("opinionLine shows the server's text and adds a reason only to 올려도 됨", () => {
    const ok = program({ name: "claude", updatable: { ok: true } });
    const brew = program({ name: "claude", updatable: { ok: false, why: "method" } });
    expect(opinionLine(undefined, ok)).toBeNull();
    expect(opinionLine({ ...ALLOW, updateText: undefined }, brew)).toBeNull();
    for (const [update, updateText] of [
      ["notify", "자동 업데이트"],
      ["notify", "안내만 (런타임 기본)"],
      ["never", "안내만 (잠금)"],
    ] as const) {
      expect(opinionLine({ ...ALLOW, update, updateText }, brew)).toBe(updateText);
    }
    expect(opinionLine(ALLOW, ok)).toBe("자동 업데이트 (올려도 됨)");
    // 읽지 못해 칸이 없는 줄은 까닭 없이 그 글만입니다.
    expect(opinionLine(ALLOW, program({ name: "claude" }))).toBe("자동 업데이트 (올려도 됨)");
    expect(opinionLine(ALLOW, brew)).toBe(
      "자동 업데이트 (올려도 됨) · 이 설치 방법은 system-ops가 올리지 못합니다",
    );
    // 장비 탓이면 글에 까닭이 이미 있어 한 번만 보입니다.
    const told = { ...ALLOW, tellOnly: true, updateText: "안내만 (회사 서버, 올려도 됨 켜짐)" };
    const corp = program({ name: "claude", updatable: { ok: false, why: "company-server" } });
    expect(opinionLine(told, corp)).toBe("안내만 (회사 서버, 올려도 됨 켜짐)");
  });

  it("opinionLine and orderLine say 기다리지 않음 only for an item that turned it on", () => {
    const ok = program({ name: "claude", updatable: { ok: true } });
    const brew = program({ name: "claude", updatable: { ok: false, why: "method" } });
    const on = itemView({ name: "claude", device: "demo-mini", noWait: true });
    expect(opinionLine(on, ok)).toBe("자동 업데이트 · 기다리지 않음");
    expect(opinionLine({ ...on, update: "never", updateText: "안내만 (잠금)" }, ok)).toBe(
      "안내만 (잠금) · 기다리지 않음",
    );
    expect(
      opinionLine({ ...on, update: "allow", updateText: "자동 업데이트 (올려도 됨)" }, brew),
    ).toBe(
      "자동 업데이트 (올려도 됨) · 기다리지 않음 · 이 설치 방법은 system-ops가 올리지 못합니다",
    );
    const at = new Date(2027, 0, 5, 7, 10).toISOString();
    const waiting = (why: OrderWhy) => ({ ...on, order: { to: "1.2.4", why, at } });
    expect(orderLine(waiting("settled"))).toBe(
      "처리 봇에게 넘김: 1.2.4 · 기다리지 않음 · 1월 5일 07:10",
    );
    expect(orderLine(waiting("urgent"))).toBe("처리 봇에게 넘김: 1.2.4 · 급함 · 1월 5일 07:10");
  });

  it("opinionLine has the seven reason texts and one fallback", () => {
    const texts: [NoUpdateReason, string][] = [
      ["method", "이 설치 방법은 system-ops가 올리지 못합니다"],
      ["daemon", "데몬을 지닌 프로그램은 system-ops가 올리지 않습니다"],
      ["other-source", "읽는 곳이 깔린 것과 달라 system-ops가 올리지 않습니다"],
      ["outside-home", "꾸러미 폴더가 홈 밖이라 system-ops가 올리지 않습니다"],
      ["company-server", "회사 서버는 system-ops가 올리지 않습니다"],
      ["company-alias", "회사 서버와 ssh 별칭이 같아 system-ops가 올리지 않습니다"],
      ["no-alias", "ssh 별칭이 없어 system-ops가 올리지 못합니다"],
    ];
    for (const [why, text] of texts) {
      expect(opinionLine(ALLOW, program({ updatable: { ok: false, why } }))).toBe(
        `자동 업데이트 (올려도 됨) · ${text}`,
      );
    }
    const fallback = "자동 업데이트 (올려도 됨) · system-ops가 올리지 못합니다";
    expect(opinionLine(ALLOW, program({ updatable: { ok: false } }))).toBe(fallback);
    for (const odd of ["unknown", "constructor", "toString", "brand-new"]) {
      const row = program({ updatable: { ok: false, why: odd as NoUpdateReason } });
      expect(opinionLine(ALLOW, row), odd).toBe(fallback);
    }
  });

  it("updateTime writes the month, the day and the time where the screen is", () => {
    expect(updateTime(AT)).toBe(WHEN);
    expect(updateTime(new Date(2026, 0, 5, 3, 7).toISOString())).toBe("1월 5일 03:07");
    expect(updateTime("not a time")).toBe("—");
  });

  it("lastUpdateLine uses the newest record of the very same name", () => {
    const older = updateRecord({
      at: new Date(2026, 11, 10, 9, 0).toISOString(),
      result: "failed",
      code: 1,
    });
    expect(lastUpdateLine(withLog([updateRecord({ at: AT }), older]), "claude", NOW)).toBe(
      `${WHEN}   2.1.97 → 2.1.98   올림`,
    );
    const words: [string, string][] = [
      ["failed", "실패"],
      ["lost", "실패"],
      ["running", "도는 중"],
      ["unknown", "알 수 없음"],
      ["brand-new", "알 수 없음"],
    ];
    for (const [word, label] of words) {
      const section = withLog([updateRecord({ at: AT, result: word as UpdateResult })]);
      expect(lastUpdateLine(section, "claude", NOW), word).toBe(
        `${WHEN}   2.1.97 → 2.1.98   ${label}`,
      );
    }
    expect(lastUpdateLine(withLog([updateRecord({ name: "codex" })]), "claude", NOW)).toBeNull();
    // 이름은 글자 그대로 견줍니다(결정 17).
    expect(lastUpdateLine(withLog([updateRecord()]), "Claude", NOW)).toBeNull();
    expect(lastUpdateLine(withLog([updateRecord()]), "claude ", NOW)).toBeNull();
    expect(lastUpdateLine(deviceSection({ name: "demo-mini" }), "claude", NOW)).toBeNull();
    expect(lastUpdateLine(null, "claude", NOW)).toBeNull();
  });

  it("lastUpdateLine skips a record of a kind this screen does not know", () => {
    const future = updateRecord({ at: AT, kind: "unknown", result: "done" });
    const known = updateRecord({ at: AT, result: "failed", code: 1, after: undefined });
    expect(lastUpdateLine(withLog([future, known]), "claude", NOW)).toBe(
      `${WHEN}   2.1.97 → 2.1.98   실패`,
    );
    expect(lastUpdateLine(withLog([future]), "claude", NOW)).toBeNull();
  });

  it("lastUpdateLine takes the later of the update log and what the bot did itself", () => {
    const EARLIER = new Date(2026, 11, 10, 9, 0).toISOString();
    const byBot = (overrides: Partial<BotRecord> = {}) =>
      botRecord({ at: AT, name: "claude", from: "2.1.98", to: "2.1.100", ...overrides });
    const lineOf = (records: UpdateRecord[] | null, botLog: BotRecord[]) =>
      lastUpdateLine(
        deviceSection({
          name: "demo-mini",
          botLog,
          ...(records === null ? {} : { updateLog: updateLog({ records }) }),
        }),
        "claude",
        NOW,
      );
    const botLine = `${WHEN}   2.1.98 → 2.1.100   올림`;
    const logLine = `${WHEN}   2.1.97 → 2.1.98   올림`;
    expect(lineOf([updateRecord({ at: EARLIER })], [byBot()])).toBe(botLine);
    expect(lineOf([updateRecord({ at: AT })], [byBot({ at: EARLIER })])).toBe(logLine);
    // 같은 때면 봇의 것입니다.
    expect(lineOf([updateRecord({ at: AT })], [byBot()])).toBe(botLine);
    // 기록 칸이 없어도 봇의 것은 보입니다. 앞의 버전을 모르면 —입니다.
    expect(lineOf(null, [byBot({ from: undefined, mark: "mismatch" })])).toBe(
      `${WHEN}   — → 2.1.100   실패 · 깔리지 않음`,
    );
    // 하지 않음은 한 일이 아니라 건너뛰고, 그 뒤의 것을 봅니다.
    const skipped = byBot({ result: "skipped", mark: "skipped" });
    expect(lineOf([updateRecord({ at: EARLIER })], [skipped])).toBe(
      "12월 10일 09:00   2.1.97 → 2.1.98   올림",
    );
    expect(lineOf(null, [skipped, byBot({ at: EARLIER, result: "failed", mark: "failed" })])).toBe(
      "12월 10일 09:00   2.1.98 → 2.1.100   실패",
    );
    expect(lineOf(null, [skipped])).toBeNull();
    // 다른 이름의 것은 보지 않습니다.
    expect(lineOf(null, [byBot({ name: "codex" })])).toBeNull();
  });

  it("lastUpdateLine skips a bot record whose mark is unknown", () => {
    const strange = botRecord({ at: AT, name: "claude", result: "unknown", mark: "unknown" });
    const known = botRecord({
      at: new Date(2026, 11, 10, 9, 0).toISOString(),
      name: "claude",
      mark: "failed",
    });
    const both = deviceSection({ botLog: [strange, known] });
    expect(lastUpdateLine(both, "claude", NOW)).toBe("12월 10일 09:00   1.2.3 → 1.3.0   실패");
    const only = deviceSection({ botLog: [strange] });
    expect(lastUpdateLine(only, "claude", NOW)).toBeNull();
    // 업데이트 기록의 표에는 그대로 보입니다.
    expect(updateLogLook(only)?.rows.map((row) => row.result)).toEqual(["알 수 없음"]);
  });

  it("lastUpdateLine does not count a record written later than now", () => {
    const later = new Date(NOW.getTime() + 60_000).toISOString();
    const bot = botRecord({ at: AT, name: "claude", mark: "mismatch" });
    const botLine = `${WHEN}   1.2.3 → 1.3.0   실패 · 깔리지 않음`;
    // 장비의 시계가 앞서 앞날로 적힌 올림이 봇의 실패를 가리지 않습니다.
    const section = deviceSection({
      updateLog: updateLog({ records: [updateRecord({ at: later })] }),
      botLog: [bot],
    });
    expect(lastUpdateLine(section, "claude", NOW)).toBe(botLine);
    // 봇의 것도 같은 규칙이고, 때가 지금과 같은 것은 셉니다.
    const ahead = deviceSection({ botLog: [{ ...bot, at: later, mark: "confirmed" }, bot] });
    expect(lastUpdateLine(ahead, "claude", NOW)).toBe(botLine);
    expect(lastUpdateLine(ahead, "claude", new Date(later))).toMatch(/올림$/);
  });

  it("programRows dims the last-result line only when the log of a read section is a past one", () => {
    const programs = [program({ name: "claude" }), program({ name: "codex" })];
    const records = [updateRecord({ at: AT })];
    const rowsOf = (section: DeviceSection) =>
      (programRows(reportsOf([section]), MINI, [], NOW) ?? []).map((r) => [
        r.name,
        r.lastUpdate,
        r.lastUpdateDimmed,
      ]);
    const line = `${WHEN}   2.1.97 → 2.1.98   올림`;
    // 읽은 구역의 지난 기록 칸: 줄은 남고 흐리게 그립니다. 기록이 없는 줄은 흐리지 않습니다.
    const past = updateLog({ state: "unread", records });
    expect(rowsOf(deviceSection({ name: "demo-mini", programs, updateLog: past }))).toEqual([
      ["claude", line, true],
      ["codex", null, false],
    ]);
    // 그 줄이 봇의 것이어도 흐리게 그립니다. 읽지 못한 기록에 더 늦은 것이 있을 수 있습니다.
    const botLog = [botRecord({ at: AT, name: "codex" })];
    expect(rowsOf(deviceSection({ name: "demo-mini", programs, updateLog: past, botLog }))).toEqual(
      [
        ["claude", line, true],
        ["codex", `${WHEN}   1.2.3 → 1.3.0   올림`, true],
      ],
    );
    // 이번에 읽은 기록 칸은 흐리지 않습니다.
    const read = updateLog({ state: "read", records });
    expect(rowsOf(deviceSection({ name: "demo-mini", programs, updateLog: read }))).toEqual([
      ["claude", line, false],
      ["codex", null, false],
    ]);
    // 닿지 못한 구역은 표 전체가 흐려 줄만 한 번 더 흐리지 않습니다.
    const lost = deviceSection({
      name: "demo-mini",
      state: "unreachable",
      programs,
      updateLog: past,
    });
    expect(rowsOf(lost)).toEqual([
      ["claude", line, false],
      ["codex", null, false],
    ]);
  });

  it("guidePlace picks the place from the head of the command", () => {
    expect(guidePlace(CMD, "demo-mini")).toBe("system-ops를 켠 장비에서");
    expect(guidePlace("brew upgrade gh", "demo-mini")).toBe("demo-mini에서");
    expect(guidePlace("rustup update", "demo-mini")).toBe("demo-mini에서");
  });

  it("a carried system-ops command still says system-ops를 켠 장비에서", () => {
    // 읽지 못한 구역: 줄은 지난 값으로 채워져 updatable 칸이 없고, 결과는 이어 온 것입니다.
    const section = deviceSection({
      name: "demo-mini",
      state: "unread",
      programs: [
        program({ name: "claude", status: "unread", problem: "failed", version: "2.1.97" }),
      ],
    });
    const rows = programRows(
      reportsOf([section], [result("outdated", "claude", { suggestion: CMD })]),
      MINI,
      [],
      NOW,
    );
    expect(rows?.[0]).toMatchObject({ suggestion: CMD, guidePlace: "system-ops를 켠 장비에서" });
  });

  it("programRows fills the three lines from the item, the section and the finding", () => {
    const section = deviceSection({
      name: "demo-mini",
      programs: [
        program({
          name: "claude",
          version: "2.1.97",
          latest: "2.1.98",
          status: "behind",
          updatable: { ok: true },
        }),
        program({ name: "codex" }),
        program({ name: "gh" }),
      ],
      updateLog: updateLog({ records: [updateRecord({ at: AT })] }),
    });
    const items = [
      ALLOW,
      itemView({ name: "codex", device: "demo-mini" }),
      // 다른 장비의 같은 이름 항목은 쓰지 않습니다.
      itemView({ name: "gh", device: "demo-other", update: "allow" }),
    ];
    const findings = [
      result("outdated", "claude", { suggestion: CMD }),
      // 실패 결과의 안내 글은 명령이 아니라 셋째 줄에 싣지 않습니다.
      result("update-failed", "codex", {
        severity: "high",
        suggestion: "demo-mini의 터미널에서 직접 올려 보고 오류를 확인하세요",
      }),
    ];
    const rows = programRows(reportsOf([section], findings), MINI, items, NOW) ?? [];
    expect(
      rows.map((r) => [r.name, r.opinionLine, r.lastUpdate, r.suggestion, r.guidePlace]),
    ).toEqual([
      [
        "claude",
        "자동 업데이트 (올려도 됨)",
        `${WHEN}   2.1.97 → 2.1.98   올림`,
        CMD,
        "system-ops를 켠 장비에서",
      ],
      ["codex", "자동 업데이트", null, null, null],
      ["gh", null, null, null, null],
    ]);
  });

  it("tabMark counts the update-failed finding of that device", () => {
    const failed = result("update-failed", "claude", { severity: "high", category: "version" });
    const reports = reportsOf([deviceSection({ name: "demo-mini" })], [failed]);
    expect(tabMark(reports, MINI, [])).toMatchObject({ count: 1, highest: "high" });
    expect(tabMark(reports, { ...MINI, name: "demo-other" }, [])).toMatchObject({
      count: 0,
      highest: null,
    });
  });
});

describe("update log", () => {
  const READ_AT = new Date(2026, 11, 17, 9, 2).toISOString();
  const LOG_AT = new Date(2026, 11, 17, 3, 0).toISOString();
  // 실패의 본보기는 after가 없는 기록에서 시작합니다(updateRecord의 기본값에는 after가 있습니다).
  const failed = (overrides: Partial<UpdateRecord> = {}) =>
    updateRecord({ result: "failed", after: undefined, ...overrides });

  it("updateLogLook is null when the section has no updateLog", () => {
    expect(updateLogLook(deviceSection())).toBeNull();
    expect(updateLogLook(null)).toBeNull();
  });

  it("lists the newest ten records with the texts of 그림 2", () => {
    const newest = failed({ at: LOG_AT, from: "2.1.98", to: "2.1.100", after: "2.1.98", code: 0 });
    const older = Array.from({ length: 11 }, (_, hour) =>
      updateRecord({ at: new Date(2026, 11, 16, hour, 0).toISOString() }),
    );
    const look = updateLogLook(
      deviceSection({ updateLog: updateLog({ readAt: READ_AT, records: [newest, ...older] }) }),
    );
    expect(look?.rows).toHaveLength(10);
    expect(look?.rows[0]).toMatchObject({
      at: "12월 17일 03:00",
      name: "claude",
      versions: "2.1.98 → 2.1.100",
      result: "실패 (올린 뒤 버전이 2.1.98입니다)",
      route: "올려도 됨",
    });
    expect(look).toMatchObject({ readText: "12월 17일 09:02에 읽음", note: null, dimmed: false });
  });

  it("says there is nothing when the list is empty", () => {
    for (const state of ["absent", "read"] as const) {
      const look = updateLogLook(deviceSection({ updateLog: updateLog({ state }) }));
      expect(look, state).toMatchObject({
        note: "이 장비에 남은 업데이트 기록이 없습니다.",
        rows: [],
        dimmed: false,
      });
    }
  });

  it("dims the last list and says it was not read", () => {
    const kept = updateLog({ state: "unread", readAt: READ_AT, records: [updateRecord()] });
    expect(updateLogLook(deviceSection({ updateLog: kept }))).toMatchObject({
      readText: "12월 17일 09:02에 읽음",
      note: "이번 점검에서 기록을 읽지 못했습니다.",
      dimmed: true,
    });
    expect(updateLogLook(deviceSection({ updateLog: kept }))?.rows).toHaveLength(1);
    const none = updateLog({ state: "unread", readAt: null, records: [] });
    expect(updateLogLook(deviceSection({ updateLog: none }))).toMatchObject({
      readText: null,
      note: UPDATES_UNREAD_MESSAGE,
      rows: [],
    });
  });

  it("treats a state this screen does not know like a log that was not read", () => {
    const future = updateLog({ state: "unknown", records: [updateRecord()] });
    const look = updateLogLook(deviceSection({ updateLog: future }));
    expect(look).toMatchObject({ note: UPDATES_UNREAD_MESSAGE, dimmed: true });
    expect(look?.rows).toHaveLength(1);
    const empty = updateLog({ state: "unknown", records: [] });
    expect(updateLogLook(deviceSection({ updateLog: empty }))).toMatchObject({
      note: UPDATES_UNREAD_MESSAGE,
      rows: [],
    });
  });

  it("dims the list of a device that was not reached", () => {
    const log = updateLog({ records: [updateRecord()] });
    for (const state of ["unreachable", "unread"] as const) {
      expect(updateLogLook(deviceSection({ state, updateLog: log })), state).toMatchObject({
        note: null,
        dimmed: true,
      });
    }
  });

  it("each failure has its cause text", () => {
    const cases: [UpdateRecord, string][] = [
      [failed({ timedOut: true, after: "2.1.97" }), "시간 초과"],
      [updateRecord({ result: "lost", after: undefined }), "끝난 기록이 없습니다"],
      [failed({ code: 7, after: "2.1.97" }), "종료 코드 7"],
      [failed({ code: 0, after: "2.1.97" }), "올린 뒤 버전이 2.1.97입니다"],
      [failed({ code: 0 }), "올린 뒤 버전을 읽지 못했습니다"],
    ];
    for (const [record, text] of cases) {
      expect(updateFailureText(record), text).toBe(text);
      expect(updateResultText(record), text).toBe(`실패 (${text})`);
    }
  });

  it("an unknown result word is never shown as 올림", () => {
    expect(updateResultText(updateRecord())).toBe("올림");
    expect(updateResultText(updateRecord({ result: "running" }))).toBe("도는 중");
    for (const word of ["unknown", "brand-new", "constructor"]) {
      expect(updateResultText(updateRecord({ result: word as UpdateResult })), word).toBe(
        "알 수 없음",
      );
    }
    const routes = ["direct", "allowed", "screen", "unknown", "brand-new"].map((route) =>
      updateRecord({ route: route as UpdateRoute }),
    );
    const look = updateLogLook(deviceSection({ updateLog: updateLog({ records: routes }) }));
    expect(look?.rows.map((r) => r.route)).toEqual(["직접", "올려도 됨", "화면", "—", "—"]);
  });

  it("mixes what the bot did itself into the update log, newest first", () => {
    const look = updateLogLook(
      deviceSection({
        updateLog: updateLog({
          records: [updateRecord({ at: "2026-12-16T12:40:00Z", name: "claude" })],
        }),
        botLog: [
          {
            at: "2026-12-17T07:10:00Z",
            name: "demo-cli",
            from: "1.2.3",
            to: "1.3.0",
            result: "ok",
            mark: "mismatch",
          },
        ],
      }),
    );
    expect(look?.rows.map((row) => [row.name, row.route, row.result])).toEqual([
      ["demo-cli", "봇이 직접", "실패 · 깔리지 않음"],
      ["claude", "올려도 됨", "올림"],
    ]);
  });

  it("puts the bot's record first at the same time and keeps the order of each list", () => {
    const at = (day: number) => `2026-12-${day}T01:00:00Z`;
    const look = updateLogLook(
      deviceSection({
        updateLog: updateLog({
          records: [
            updateRecord({ at: at(17), name: "log-17" }),
            updateRecord({ at: at(15), name: "log-15" }),
          ],
        }),
        // 나노초까지 적힌 때도 글자가 아니라 때로 견줍니다.
        botLog: [
          botRecord({ at: "2026-12-17T01:00:00.000000000Z", name: "bot-17" }),
          botRecord({ at: at(16), name: "bot-16" }),
          botRecord({ at: at(14), name: "bot-14" }),
        ],
      }),
    );
    expect(look?.rows.map((row) => row.name)).toEqual([
      "bot-17",
      "log-17",
      "bot-16",
      "log-15",
      "bot-14",
    ]);
    // 줄의 열쇠는 겹치지 않습니다.
    expect(new Set(look?.rows.map((row) => row.key)).size).toBe(5);
  });

  it("each mark of the bot has its text and an unknown one is never shown as 올림", () => {
    const marks: [string, string][] = [
      ["confirmed", "올림"],
      ["mismatch", "실패 · 깔리지 않음"],
      ["failed", "실패"],
      ["pending", "확인 전"],
      ["skipped", "하지 않음"],
      ["unknown", "알 수 없음"],
      ["brand-new", "알 수 없음"],
      ["constructor", "알 수 없음"],
    ];
    const botLog = marks.map(([mark]) => botRecord({ mark: mark as BotMark }));
    const look = updateLogLook(deviceSection({ botLog }));
    expect(look?.rows.map((row) => row.result)).toEqual(marks.map(([, text]) => text));
    expect(look?.rows.map((row) => row.route)).toEqual(marks.map(() => "봇이 직접"));
  });

  it("shows the table of a section that has only what the bot did", () => {
    const at = new Date(2026, 11, 17, 7, 10).toISOString();
    const botLog = [botRecord({ at }), botRecord({ at, from: undefined })];
    const look = updateLogLook(deviceSection({ botLog }));
    expect(look).toMatchObject({ readText: null, note: null, dimmed: false });
    expect(look?.rows.map((row) => [row.at, row.versions])).toEqual([
      ["12월 17일 07:10", "1.2.3 → 1.3.0"],
      ["12월 17일 07:10", "— → 1.3.0"],
    ]);
    expect(updateLogLook(deviceSection({ state: "unreachable", botLog }))?.dimmed).toBe(true);
    // 둘 다 없으면 묶음을 그리지 않습니다.
    expect(updateLogLook(deviceSection({ botLog: [] }))).toBeNull();
  });

  it("does not say there is nothing when the bot did something", () => {
    const botLog = [botRecord()];
    for (const state of ["absent", "read"] as const) {
      const look = updateLogLook(deviceSection({ updateLog: updateLog({ state }), botLog }));
      expect(look, state).toMatchObject({ note: null, dimmed: false });
      expect(look?.rows, state).toHaveLength(1);
    }
    // 기록을 읽지 못했다는 글과 흐림은 봇의 것이 있어도 그대로입니다.
    const unread = updateLog({ state: "unread" });
    expect(updateLogLook(deviceSection({ updateLog: unread, botLog }))).toMatchObject({
      note: UPDATES_UNREAD_MESSAGE,
      dimmed: true,
    });
  });

  it("cuts the mixed list to ten", () => {
    const hour = (n: number) => new Date(2026, 11, 16, n, 0).toISOString();
    // 봇의 것은 홀수 시, 기록은 짝수 시이고 저마다 여덟입니다(새 것부터).
    const hours = [7, 6, 5, 4, 3, 2, 1, 0];
    const look = updateLogLook(
      deviceSection({
        updateLog: updateLog({
          records: hours.map((n) => updateRecord({ at: hour(n * 2), name: `h${n * 2}` })),
        }),
        botLog: hours.map((n) => botRecord({ at: hour(n * 2 + 1), name: `h${n * 2 + 1}` })),
      }),
    );
    expect(look?.rows.map((row) => row.name)).toEqual(
      [15, 14, 13, 12, 11, 10, 9, 8, 7, 6].map((n) => `h${n}`),
    );
  });
});

describe("update button condition", () => {
  const MINI = deviceView({ name: "demo-mini", kind: "pc", scope: "company", ssh: "demo-mini" });
  const ALLOW = itemView({ name: "claude", device: "demo-mini", update: "allow" });
  const found = (rule: "eol" | "outdated") =>
    finding({
      id: `program.${rule}:demo-mini/claude`,
      menu: "program",
      project: null,
      host: "demo-mini",
    });
  const claude = (overrides: Partial<ProgramVersion> = {}) =>
    program({
      name: "claude",
      status: "behind",
      version: "2.1.97",
      latest: "2.1.98",
      updatable: { ok: true },
      ...overrides,
    });
  // 회사 장비 demo-mini의 줄 하나의 update 칸입니다.
  const updateOf = (p: ProgramVersion, findings: Finding[], items: ItemView[]) =>
    programRows(
      {
        personal: null,
        local: report("local", {
          devices: [deviceSection({ name: "demo-mini", programs: [p] })],
          findings,
        }),
        errors: [],
      },
      MINI,
      items,
      NOW,
    )?.[0]?.update;

  it("a row offers the update only with allow, an updatable line and a finding", () => {
    expect(updateOf(claude(), [found("outdated")], [ALLOW])).toEqual({ device: "demo-mini" });
    expect(updateOf(claude({ status: "eol" }), [found("eol")], [ALLOW])).toEqual({
      device: "demo-mini",
    });
    // 1: 올려도 됨
    expect(updateOf(claude(), [found("outdated")], [{ ...ALLOW, update: "notify" }])).toBeNull();
    expect(updateOf(claude(), [found("outdated")], [{ ...ALLOW, update: undefined }])).toBeNull();
    expect(updateOf(claude(), [found("outdated")], [{ ...ALLOW, update: "never" }])).toBeNull();
    expect(updateOf(claude(), [found("outdated")], [])).toBeNull();
    // 2: 올릴 수 있는 줄(칸이 없는 줄도 아님)
    expect(
      updateOf(
        claude({ updatable: { ok: false, why: "company-alias" } }),
        [found("outdated")],
        [ALLOW],
      ),
    ).toBeNull();
    expect(updateOf(claude({ updatable: undefined }), [found("outdated")], [ALLOW])).toBeNull();
    // 3: 뒤처짐이나 지원 종료 결과
    expect(updateOf(claude(), [], [ALLOW])).toBeNull();
  });

  it("a row that will end in 하지 못함 still offers the update", () => {
    // 넘겨받은 B3: ok가 참이면 꼬리가 붙은 버전에도 단추가 있습니다. 누르면 하지 못함 한 줄이 옵니다.
    expect(updateOf(claude({ version: "2.1.97-beta.1" }), [found("outdated")], [ALLOW])).toEqual({
      device: "demo-mini",
    });
  });

  it("the opinion of another device's item does not count", () => {
    expect(updateOf(claude(), [found("outdated")], [{ ...ALLOW, device: "demo-book" }])).toBeNull();
  });
});

describe("vulnerability line", () => {
  const MINI = deviceView({ name: "demo-mini", kind: "pc", scope: "company", ssh: "demo-mini" });
  const CMD = "system-ops update program 'codex' --device 'demo-mini'";
  const TITLE = "codex 0.179.0에 알려진 취약점 2개 (고친 버전 0.180.1)";
  const MALICIOUS = "악성으로 알려진 버전 · 지우고 비밀값을 바꾸세요";
  const result = (
    rule: "eol" | "outdated" | "vuln",
    overrides: Partial<Finding> = {},
    name = "codex",
    device = "demo-mini",
  ) =>
    finding({
      id: `program.${rule}:${device}/${name}`,
      menu: "program",
      project: null,
      host: device,
      ...overrides,
    });
  const VULN: ProgramVuln = {
    count: 2,
    unfixed: 0,
    fixed: "0.180.1",
    mark: "0a1b2c3d",
    malicious: false,
  };
  // 취약점 결과 하나입니다. 기본값은 고친 버전이 있는 취약점 둘, 등급은 높음입니다.
  const vuln = (overrides: Partial<ProgramVuln> = {}, severity: Severity = "high") =>
    result("vuln", { severity, title: TITLE, programVuln: { ...VULN, ...overrides } });
  const codex = (overrides: Partial<ProgramVersion> = {}) =>
    program({
      name: "codex",
      status: "behind",
      version: "0.179.0",
      latest: "0.180.1",
      ...overrides,
    });
  // 회사 장비 demo-mini의 줄 하나입니다.
  const rowOf = (p: ProgramVersion, findings: Finding[], items: ItemView[] = []) =>
    programRows(
      {
        personal: null,
        local: report("local", {
          devices: [deviceSection({ name: "demo-mini", programs: [p] })],
          findings,
        }),
        errors: [],
      },
      MINI,
      items,
      NOW,
    )?.[0];

  it("vulnLine writes the count, the fixed version and the finding's severity", () => {
    const cases: [Partial<ProgramVuln>, Severity, string][] = [
      [{}, "high", "취약점 2개 · 고친 버전 0.180.1"],
      [{ count: 1, unfixed: 1, fixed: undefined }, "medium", "취약점 1개 · 고친 버전 없음"],
      [{ count: 1, unfixed: 1, fixed: "" }, "medium", "취약점 1개 · 고친 버전 없음"],
      [{ count: 3, unfixed: 1 }, "low", "취약점 3개 · 고친 버전 0.180.1 (없는 것 1개)"],
    ];
    for (const [overrides, severity, text] of cases) {
      expect(vulnLine(vuln(overrides, severity)), text).toEqual({ text, severity });
    }
  });

  it("vulnLine says to remove a malicious version whatever the counts are", () => {
    for (const overrides of [{}, { count: 1, unfixed: 1, fixed: undefined }]) {
      expect(vulnLine(vuln({ ...overrides, malicious: true }, "urgent"))).toEqual({
        text: MALICIOUS,
        severity: "urgent",
      });
    }
  });

  it("vulnLine is null without a finding and falls back to the title without the field", () => {
    expect(vulnLine(undefined)).toBeNull();
    const bare = result("vuln", { severity: "medium", title: TITLE });
    expect("programVuln" in bare).toBe(false);
    expect(vulnLine(bare)).toEqual({ text: TITLE, severity: "medium" });
    // 손으로 고친 보고서처럼 null이 와도 없는 칸으로 봅니다. null은 타입에 없습니다(아래 줄을 tsc가 봅니다).
    // @ts-expect-error programVuln에 null을 넣을 수 없습니다.
    expect(vulnLine({ ...bare, programVuln: null })?.text).toBe(TITLE);
  });

  it("programRows keeps the ended text, the vulnerability line and the missed mark together", () => {
    const ended = { cycle: "0", on: null, newest: null };
    const row = rowOf(codex({ status: "eol", ended, vulnMissed: true }), [result("eol"), vuln()]);
    expect(row).toMatchObject({
      remark: "0.x는 지원이 끝났습니다.",
      vuln: { text: "취약점 2개 · 고친 버전 0.180.1", severity: "high" },
      vulnMissed: true,
    });
  });

  it("programRows marks a missed row without a finding and leaves other rows alone", () => {
    expect(rowOf(codex({ vulnMissed: true }), [])).toMatchObject({ vuln: null, vulnMissed: true });
    // 칸이 없는 줄(옛 보고서, 물어서 다 읽은 줄)은 거짓입니다.
    expect("vulnMissed" in codex()).toBe(false);
    expect(rowOf(codex(), [])).toMatchObject({ vuln: null, vulnMissed: false });
  });

  it("programRows shows both lines on every status", () => {
    // 읽지 못한 줄(unread)의 결과는 지난 것을 이어 온 것입니다.
    for (const status of ["behind", "latest", "unknown", "unread"] as const) {
      const row = rowOf(codex({ status, vulnMissed: true }), [vuln()]);
      expect(row?.vuln?.severity, status).toBe("high");
      expect(row?.vulnMissed, status).toBe(true);
    }
  });

  it("programRows takes only the finding of the same device and the same name", () => {
    const others = [result("vuln", {}, "codex", "demo-other"), result("vuln", {}, "gh")];
    expect(rowOf(codex(), others)?.vuln).toBeNull();
  });

  it("a vulnerability finding alone gives neither the button nor a guide command", () => {
    const allow = itemView({ name: "codex", device: "demo-mini", update: "allow" });
    const updatable = codex({ updatable: { ok: true } });
    const malicious = {
      ...vuln({ malicious: true }, "urgent"),
      suggestion: "codex 0.179.0을 지우고, 그 장비에서 쓰던 비밀값을 바꾸세요",
    };
    const line = { text: MALICIOUS, severity: "urgent" };
    // 결과의 안내 글은 명령이 아니라 복사하는 줄로 그리지 않습니다.
    expect(rowOf(updatable, [malicious], [allow])).toMatchObject({
      vuln: line,
      update: null,
      suggestion: null,
      guidePlace: null,
    });
    // 뒤처지기도 한 줄은 악성이어도 안내 명령과 단추의 조건이 그대로입니다(설계 8.2의 19).
    const both = [malicious, result("outdated", { suggestion: CMD })];
    expect(rowOf(updatable, both, [allow])).toMatchObject({
      vuln: line,
      update: { device: "demo-mini" },
      suggestion: CMD,
    });
  });

  it("tabMark counts the vulnerability findings above low", () => {
    const reports: ReportsResponse = {
      personal: null,
      local: report("local", {
        findings: [vuln({}, "urgent"), result("vuln", { severity: "low" }, "gh")],
      }),
      errors: [],
    };
    expect(tabMark(reports, MINI, [])).toMatchObject({ count: 1, highest: "urgent" });
  });
});
