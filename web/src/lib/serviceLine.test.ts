// 프로젝트 화면 서비스 칸의 둘째 줄을 개인 보고서에서 셉니다.
import { describe, expect, it } from "vitest";
import {
  deployedContainer,
  deployedProject,
  deploySection,
  deviceSection,
  finding,
  missingProject,
  report,
} from "../test/fixtures";
import type {
  CompareResult,
  DeployCompare,
  DeployedContainer,
  DeploySection,
  DeployState,
  DeviceSection,
  DeviceState,
  Finding,
  Report,
  Severity,
} from "../types";
import type { DotTone } from "./deploy";
import { serviceLine } from "./serviceLine";

const NOW = new Date("2026-12-12T01:03:13Z");
// 3분 전, 하루 전, 이틀 전입니다.
const READ_AT = "2026-12-12T01:00:13Z";
const ONE_DAY_AGO = "2026-12-11T01:00:13Z";
const TWO_DAYS_AGO = "2026-12-10T01:00:13Z";

// 견줌에서 결과와 수만 바꿔 씁니다.
const BASE = { reason: null, base: "main", baseCommit: "a1b2c3d" } as const;
const SAME: DeployCompare = { ...BASE, result: "same", behind: 0, ahead: 0 };
const BEHIND: DeployCompare = { ...BASE, result: "behind", behind: 3, ahead: 0 };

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

// demo-home 구역 하나와 결과를 담은 개인 보고서입니다. deploy를 주지 않으면 칸이 없는 구역입니다.
function homeReport(overrides: Partial<DeviceSection> = {}, findings: Finding[] = []): Report {
  return report("personal", {
    devices: [deviceSection({ name: "demo-home", ...overrides })],
    findings,
  });
}

// demo-home에 떠 있다고 적은 demo-blog의 둘째 줄입니다.
function lineOf(personal: Report | null) {
  return serviceLine(personal, "demo-home", "demo-blog", NOW);
}

describe("serviceLine", () => {
  it("summarizes a project for the service column", () => {
    const linked = deployedProject({ name: "demo-blog", lastSeenAt: READ_AT, compare: BEHIND });
    const readNothing = (state: DeployState): Partial<DeviceSection> => ({
      deploy: deploySection({ state, readAt: null, projects: [linked] }),
    });
    const cases: {
      label: string;
      personal: Report | null;
      want: { head: string; title: string | null; dimmed: boolean; containers: string | null };
    }[] = [
      {
        label: "개인 보고서가 없음",
        personal: null,
        want: { head: "아직 읽지 않음", title: null, dimmed: false, containers: null },
      },
      {
        label: "그 서버의 구역이 없음",
        personal: report("personal", { devices: [deviceSection({ name: "demo-nas" })] }),
        want: { head: "아직 읽지 않음", title: null, dimmed: false, containers: null },
      },
      {
        label: "구역은 읽었는데 deploy가 없음",
        personal: homeReport(),
        want: { head: "아직 읽지 않음", title: null, dimmed: false, containers: null },
      },
      {
        label: "닿지 못했고 deploy가 없음",
        personal: homeReport({ state: "unreachable" }),
        want: { head: "닿지 못함", title: null, dimmed: false, containers: null },
      },
      {
        label: "장비의 state가 이 화면이 모르는 낱말이고 deploy가 없음",
        personal: homeReport({ state: "demo-new" as DeviceState }),
        want: { head: "읽지 못함", title: null, dimmed: false, containers: null },
      },
      {
        label: "장비의 state가 객체가 이미 지닌 이름이고 deploy가 없음",
        personal: homeReport({ state: "constructor" as DeviceState }),
        want: { head: "읽지 못함", title: null, dimmed: false, containers: null },
      },
      {
        label: "읽지 못했고 readAt이 null",
        personal: homeReport({ state: "unread", ...readNothing("timeout") }),
        want: { head: "읽지 못함", title: null, dimmed: false, containers: null },
      },
      {
        label: "구역은 읽었고 docker 권한이 없어 readAt이 null",
        personal: homeReport(readNothing("no-permission")),
        want: {
          head: "읽지 못함",
          title: "그 계정으로는 docker를 쓸 권한이 없습니다.",
          dimmed: false,
          containers: null,
        },
      },
      {
        label: "read인데 readAt이 null인 맞지 않는 값",
        personal: homeReport(readNothing("read")),
        want: {
          head: "읽지 못함",
          title: "읽지 못한 까닭을 알 수 없습니다.",
          dimmed: false,
          containers: null,
        },
      },
      {
        label: "표에 없는 낱말이고 readAt이 null",
        personal: homeReport(readNothing("demo-new" as DeployState)),
        want: {
          head: "읽지 못함",
          title: "읽지 못한 까닭을 알 수 없습니다.",
          dimmed: false,
          containers: null,
        },
      },
      {
        label: "readAt이 있고 그 프로젝트의 줄이 없음",
        personal: homeReport({ deploy: deploySection({ readAt: READ_AT, projects: [] }) }),
        want: { head: "아직 읽지 않음", title: null, dimmed: false, containers: null },
      },
      {
        label: "못 찾은 줄, unsorted 0",
        personal: homeReport({
          deploy: deploySection({
            readAt: READ_AT,
            unsorted: 0,
            projects: [missingProject({ name: "demo-blog" })],
          }),
        }),
        want: { head: "찾지 못함", title: null, dimmed: false, containers: null },
      },
      {
        label: "못 찾은 줄, unsorted 1",
        personal: homeReport({
          deploy: deploySection({
            readAt: READ_AT,
            unsorted: 1,
            projects: [missingProject({ name: "demo-blog" })],
          }),
        }),
        want: { head: "찾지 못했을 수 있음", title: null, dimmed: false, containers: null },
      },
      {
        label: "이어진 줄",
        personal: homeReport({
          deploy: deploySection({ readAt: READ_AT, unsorted: 0, projects: [linked] }),
        }),
        want: { head: "3커밋 뒤", title: null, dimmed: false, containers: "컨테이너 1개" },
      },
    ];
    for (const c of cases) {
      const got = lineOf(c.personal);
      expect(
        {
          head: got.head,
          title: got.title,
          dimmed: got.dimmed,
          containers: got.containers?.text ?? null,
        },
        c.label,
      ).toEqual(c.want);
    }
  });

  it("writes only the compare head and colors it by the finding with the same name", () => {
    const heads: [DeployCompare, string][] = [
      [SAME, "같음"],
      [BEHIND, "3커밋 뒤"],
      [{ ...BASE, result: "behind", behind: null, ahead: null }, "뒤처짐"],
      [{ ...BASE, result: "ahead", behind: 0, ahead: 2 }, "2커밋 앞"],
      [{ ...BASE, result: "ahead", behind: null, ahead: null }, "앞섬"],
      [{ ...BASE, result: "diverged", behind: 3, ahead: 2 }, "갈라짐"],
      [
        { ...BASE, result: "missing-commit", behind: null, ahead: null },
        "system-ops를 켠 장비에 없는 커밋",
      ],
      [
        { ...BASE, result: "not-comparable", reason: "no-folder", behind: null, ahead: null },
        "견줄 수 없음",
      ],
      [
        { ...BASE, result: "unknown", reason: "no-commit", behind: null, ahead: null },
        "알 수 없음",
      ],
      [{ ...BASE, result: "demo-new" as CompareResult, behind: null, ahead: null }, "알 수 없음"],
    ];
    for (const [compare, head] of heads) {
      const got = lineOf(
        homeReport({
          deploy: deploySection({
            readAt: READ_AT,
            unsorted: 0,
            projects: [deployedProject({ name: "demo-blog", lastSeenAt: READ_AT, compare })],
          }),
        }),
      );
      expect(got.head, compare.result).toBe(head);
      expect(got.headTone, compare.result).toBeNull();
    }

    // 이어진 줄은 deploy.mismatch, 못 찾은 줄은 deploy.gone만 보고, 이름이 글자 그대로 같은 결과만 씁니다.
    const linkedDeploy = (compare: DeployCompare) =>
      deploySection({
        readAt: READ_AT,
        unsorted: 0,
        projects: [deployedProject({ name: "demo-blog", lastSeenAt: READ_AT, compare })],
      });
    const missingDeploy = deploySection({
      readAt: READ_AT,
      unsorted: 0,
      projects: [missingProject({ name: "demo-blog" })],
    });
    // 서버 탭에서는 같음이 초록인 줄입니다: 근원이 이미지 라벨이고 일부가 아니며 가르지 못한 묶음이 없습니다.
    const greenSame = deploySection({
      readAt: READ_AT,
      unsorted: 0,
      unregistered: [],
      projects: [
        deployedProject({
          name: "demo-blog",
          lastSeenAt: READ_AT,
          compare: SAME,
          commit: { value: "4f2a9c1" + "0".repeat(33), source: "image-label", partial: false },
        }),
      ],
    });
    const tones: [string, DeploySection, Finding[], Severity | null][] = [
      [
        "같은 이름의 deploy.mismatch",
        linkedDeploy(BEHIND),
        [deployFinding("mismatch", "demo-blog", { severity: "medium" })],
        "medium",
      ],
      [
        "같음이어도 deploy.mismatch가 있으면 그 등급",
        linkedDeploy(SAME),
        [deployFinding("mismatch", "demo-blog", { severity: "high" })],
        "high",
      ],
      [
        "다른 서버의 같은 프로젝트와 앞부분만 같은 프로젝트",
        linkedDeploy(BEHIND),
        [
          deployFinding("mismatch", "demo-blog", { severity: "high" }, "demo-nas"),
          deployFinding("mismatch", "demo-blog-old", { severity: "high" }),
        ],
        null,
      ],
      [
        "못 찾은 줄의 deploy.gone",
        missingDeploy,
        [deployFinding("gone", "demo-blog", { severity: "high" })],
        "high",
      ],
      [
        "못 찾은 줄은 deploy.mismatch를 보지 않음",
        missingDeploy,
        [deployFinding("mismatch", "demo-blog", { severity: "high" })],
        null,
      ],
      ["서버 탭에서 초록인 같음", greenSame, [], null],
      [
        "deploy.repo-token은 보지 않음",
        linkedDeploy(BEHIND),
        [deployFinding("repo-token", "demo-blog", { severity: "urgent" })],
        null,
      ],
    ];
    for (const [label, deploy, findings, tone] of tones) {
      expect(lineOf(homeReport({ deploy }, findings)).headTone, label).toBe(tone);
    }
  });

  it("counts the flagged containers and paints the dot green only when every container passes", () => {
    // 초록의 조건에 맞는 컨테이너의 칸입니다.
    const green = { status: "running", health: "healthy", restarts: 0 } as const;
    const web = deployedContainer({ name: "demo-blog-web-1", ...green });
    const db = deployedContainer({
      name: "demo-blog-db-1",
      service: "db",
      ...green,
      health: "none",
    });
    const worker = (overrides: Partial<DeployedContainer>) =>
      deployedContainer({ name: "demo-blog-worker-1", ...green, ...overrides });
    // 초록인 것 하나와 초록이 아닌 것 하나입니다.
    const grayTwo = { dot: "neutral", text: "컨테이너 2개", flagged: false } as const;
    const cases: [
      string,
      DeployedContainer[],
      Finding[],
      { dot: DotTone; text: string; flagged: boolean },
    ][] = [
      [
        "결과가 있는 컨테이너 하나와 줄에 없는 컨테이너의 결과",
        [web, db],
        [
          deployFinding("container", "demo-blog/demo-blog-web-1", { severity: "urgent" }),
          deployFinding("container", "demo-blog/demo-blog-old-1", { severity: "medium" }),
        ],
        { dot: "urgent", text: "컨테이너 2개 가운데 1개 문제", flagged: true },
      ],
      [
        "결과가 있는 컨테이너 둘",
        [web, db],
        [
          deployFinding("container", "demo-blog/demo-blog-web-1", { severity: "medium" }),
          deployFinding("container", "demo-blog/demo-blog-db-1", { severity: "high" }),
        ],
        { dot: "high", text: "컨테이너 2개 가운데 2개 문제", flagged: true },
      ],
      [
        "모두 초록의 조건에 맞음(다시 시작 4번까지)",
        [web, db, worker({ restarts: 4 })],
        [],
        { dot: "ok", text: "컨테이너 3개", flagged: false },
      ],
      ["다시 시작 수를 모름", [web, worker({ restarts: null })], [], grayTwo],
      ["다시 시작 5번", [web, worker({ restarts: 5 })], [], grayTwo],
      ["상태 확인 중", [web, worker({ health: "starting" })], [], grayTwo],
      ["상태 확인 실패", [web, worker({ health: "unhealthy" })], [], grayTwo],
      ["멈춤", [web, worker({ status: "exited", exitCode: 0 })], [], grayTwo],
      [
        "컨테이너가 없는 이어진 줄",
        [],
        [],
        { dot: "neutral", text: "컨테이너 알 수 없음", flagged: false },
      ],
    ];
    for (const [label, containers, findings, want] of cases) {
      const got = lineOf(
        homeReport(
          {
            deploy: deploySection({
              readAt: READ_AT,
              unsorted: 0,
              projects: [
                deployedProject({
                  name: "demo-blog",
                  linkedBy: "image-name",
                  lastSeenAt: READ_AT,
                  compare: BEHIND,
                  containers,
                }),
              ],
            }),
          },
          findings,
        ),
      );
      expect(got.containers, label).toEqual(want);
    }

    // linkedBy가 없어도 컨테이너가 있으면 이어진 줄입니다(찾지 못함이 아님).
    const noLink = lineOf(
      homeReport({
        deploy: deploySection({
          readAt: READ_AT,
          unsorted: 0,
          projects: [
            deployedProject({
              name: "demo-blog",
              linkedBy: null,
              lastSeenAt: READ_AT,
              compare: BEHIND,
              containers: [web],
            }),
          ],
        }),
      }),
    );
    expect(noLink.head).toBe("3커밋 뒤");
    expect(noLink.containers?.text).toBe("컨테이너 1개");
  });

  it("dims a stale table by its read time and a stale row by its last seen time", () => {
    const row = (lastSeenAt: string | null) =>
      deployedProject({ name: "demo-blog", lastSeenAt, compare: BEHIND });
    const staleRowTitle =
      "서버의 답을 다 읽지 못해 찾지 못했을 수 있습니다 (마지막으로 본 때: 2일 전)";
    const unknownSeenTitle =
      "서버의 답을 다 읽지 못해 찾지 못했을 수 있습니다 (마지막으로 본 때: 알 수 없음)";
    const cases: [
      string,
      Report,
      { head: string; staleRow: boolean; dimmed: boolean; title: string | null },
    ][] = [
      [
        "닿지 못한 구역의 지난 표",
        homeReport({
          state: "unreachable",
          deploy: deploySection({
            readAt: TWO_DAYS_AGO,
            unsorted: 0,
            projects: [row(TWO_DAYS_AGO)],
          }),
        }),
        { head: "3커밋 뒤", staleRow: false, dimmed: true, title: "2일 전에 읽은 결과입니다" },
      ],
      [
        "docker만 읽지 못한 지난 표",
        homeReport({
          deploy: deploySection({
            state: "cut",
            readAt: TWO_DAYS_AGO,
            unsorted: 0,
            projects: [row(TWO_DAYS_AGO)],
          }),
        }),
        { head: "3커밋 뒤", staleRow: false, dimmed: true, title: "2일 전에 읽은 결과입니다" },
      ],
      [
        "지난 표의 못 찾은 줄",
        homeReport({
          deploy: deploySection({
            state: "timeout",
            readAt: TWO_DAYS_AGO,
            unsorted: 0,
            projects: [missingProject({ name: "demo-blog" })],
          }),
        }),
        { head: "찾지 못함", staleRow: false, dimmed: true, title: "2일 전에 읽은 결과입니다" },
      ],
      [
        "지난 표에 그 프로젝트의 줄이 없음",
        homeReport({
          deploy: deploySection({ state: "timeout", readAt: TWO_DAYS_AGO, projects: [] }),
        }),
        { head: "아직 읽지 않음", staleRow: false, dimmed: false, title: null },
      ],
      [
        "새 표의 지난 줄",
        homeReport({
          deploy: deploySection({
            readAt: ONE_DAY_AGO,
            unsorted: 0,
            projects: [row(TWO_DAYS_AGO)],
          }),
        }),
        { head: "3커밋 뒤", staleRow: true, dimmed: true, title: staleRowTitle },
      ],
      [
        "lastSeenAt이 null인 이어진 줄",
        homeReport({
          deploy: deploySection({ readAt: ONE_DAY_AGO, unsorted: 0, projects: [row(null)] }),
        }),
        { head: "3커밋 뒤", staleRow: true, dimmed: true, title: unknownSeenTitle },
      ],
      [
        "lastSeenAt을 때로 읽지 못하는 이어진 줄",
        homeReport({
          deploy: deploySection({
            readAt: ONE_DAY_AGO,
            unsorted: 0,
            projects: [row("not-a-time")],
          }),
        }),
        { head: "3커밋 뒤", staleRow: true, dimmed: true, title: unknownSeenTitle },
      ],
      [
        "지난 표의 지난 줄은 지난 줄의 것",
        homeReport({
          state: "unreachable",
          deploy: deploySection({
            readAt: ONE_DAY_AGO,
            unsorted: 0,
            projects: [row(TWO_DAYS_AGO)],
          }),
        }),
        { head: "3커밋 뒤", staleRow: true, dimmed: true, title: staleRowTitle },
      ],
      [
        "새 표의 새 줄",
        homeReport({
          deploy: deploySection({ readAt: READ_AT, unsorted: 0, projects: [row(READ_AT)] }),
        }),
        { head: "3커밋 뒤", staleRow: false, dimmed: false, title: null },
      ],
    ];
    for (const [label, personal, want] of cases) {
      const got = lineOf(personal);
      expect(
        { head: got.head, staleRow: got.staleRow, dimmed: got.dimmed, title: got.title },
        label,
      ).toEqual(want);
    }

    // 결과의 안내는 줄의 상태와 상관없이 그 서버의 탭을 가리킵니다.
    const fresh = lineOf(
      homeReport({
        deploy: deploySection({ readAt: READ_AT, unsorted: 0, projects: [row(READ_AT)] }),
      }),
    );
    expect(fresh.findingTitle).toBe("프로그램 관리의 demo-home 탭에서 봅니다");
  });
});
