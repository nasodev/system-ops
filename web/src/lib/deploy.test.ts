import { describe, expect, it } from "vitest";
import {
  deployedContainer,
  deployedProject,
  deploySection,
  deviceSection,
  deviceView,
  finding,
  missingProject,
  project,
  projectView,
  unregisteredDeploy,
} from "../test/fixtures";
import type {
  CommitSource,
  CompareReason,
  CompareResult,
  ContainerHealth,
  ContainerStatus,
  DeployCompare,
  DeploySection,
  DeployState,
  DeployedCommit,
  DeployedContainer,
  DeviceSection,
  Finding,
  GitSummary,
  LinkedBy,
  ProjectView,
  UnreadReason,
  UnregisteredDeploy,
} from "../types";
import {
  BLOCKED_TEXT,
  CARRIED_NOTE,
  NO_CONTAINERS_LINE,
  NO_ROWS_NOTE,
  PENDING_TEXT,
  RESTART_ALERT,
  type DeployLook,
  type RepoCell,
  baseNote,
  commitCell,
  compareCell,
  containerId,
  containerText,
  containerTitle,
  deployLook,
  deployRows,
  deployStateSentence,
  deployTableOf,
  dotTone,
  folderText,
  goneId,
  hasLinkableProjects,
  hiddenByRegistration,
  isCarried,
  isGreenContainer,
  isGreenSame,
  isLinkedRow,
  isStaleRow,
  lastReadAtOf,
  linkText,
  mismatchId,
  missingSentence,
  noContainersAnywhere,
  placeFindings,
  repoCell,
  repoOf,
  repoTokenId,
  sameRepoNames,
  staleRowNote,
  unreadReasonText,
  unsortedLine,
  visibleUnregistered,
  withCarried,
} from "./deploy";

// 본보기의 때(2026-12-12T01:00:13Z)에서 3분 뒤입니다. 시계는 바꾸지 않습니다.
const NOW = new Date("2026-12-12T01:03:13Z");

// 마흔 자 커밋은 손으로 적지 않고 앞 일곱 자에 0을 붙여 늘입니다.
const full = (short: string) => `${short}${"0".repeat(33)}`;

// 견줌 칸 하나입니다. 인자의 차례는 칸의 차례 그대로입니다.
function compareOf(
  result: CompareResult,
  reason: CompareReason | null,
  base: string | null,
  baseCommit: string | null,
  behind: number | null,
  ahead: number | null,
): DeployCompare {
  return { result, reason, base, baseCommit, behind, ahead };
}

// 개인 서버의 떠 있는 것 결과입니다. path는 "<프로젝트>"나 "<프로젝트>/<컨테이너>"입니다.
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

// 지난 결과입니다. 증거 끝에 Rust가 붙이는 표시 글을 한 줄 더합니다.
function carried(f: Finding): Finding {
  return {
    ...f,
    evidence: [...f.evidence, "이번 점검에서 확인하지 못해 지난 결과를 그대로 둡니다"],
  };
}

describe("deploy", () => {
  // Rust 시험 each_deploy_state_has_the_designed_sentence, the_read_state_has_an_empty_sentence와 같은 글을 못 박습니다.
  it("gives the designed sentence for every deploy state", () => {
    const sentences: [DeployState, string][] = [
      ["read", ""],
      ["no-docker", "그 서버에서 docker 명령을 찾지 못했습니다."],
      ["no-path", "셸의 PATH를 읽지 못해 docker를 찾지 못했습니다."],
      ["no-permission", "그 계정으로는 docker를 쓸 권한이 없습니다."],
      ["no-daemon", "docker가 켜져 있지 않습니다."],
      ["failed", "docker 명령이 실패했습니다."],
      ["timeout", "시간 안에 다 읽지 못했습니다."],
      ["cut", "답이 중간에 끊겨 다 읽지 못했습니다."],
      ["too-many", "컨테이너가 너무 많아 다 읽지 못했습니다."],
      ["unknown", "읽지 못한 까닭을 알 수 없습니다."],
      // 표에 없는 낱말과 객체가 이미 지닌 이름도 받아 주는 낱말의 문장입니다.
      ["demo-new" as DeployState, "읽지 못한 까닭을 알 수 없습니다."],
      ["constructor" as DeployState, "읽지 못한 까닭을 알 수 없습니다."],
      ["toString" as DeployState, "읽지 못한 까닭을 알 수 없습니다."],
      ["__proto__" as DeployState, "읽지 못한 까닭을 알 수 없습니다."],
    ];
    expect(sentences.map(([state]) => deployStateSentence(state))).toEqual(
      sentences.map(([, sentence]) => sentence),
    );
  });

  // Rust 시험 restarts_at_the_alert_make_a_medium_finding와 같은 수를 못 박습니다.
  it("keeps the restart alert at five like the rule", () => {
    expect(RESTART_ALERT).toBe(5);
  });

  it("names how a row was linked", () => {
    const words: [LinkedBy | null, { title: string | null; note: string | null }][] = [
      ["source-label", { title: "원격 주소로 이음 (이미지의 소스 라벨)", note: null }],
      ["image-name", { title: "원격 주소로 이음 (이미지 이름)", note: null }],
      ["folder-remote", { title: "원격 주소로 이음 (서버 폴더의 원격 주소)", note: null }],
      [
        "compose-name",
        {
          title: "원격 주소로는 잇지 못해 이름이 같은 것을 이었습니다. 다른 것일 수 있습니다",
          note: "이름으로 이음",
        },
      ],
      [
        "container-name",
        {
          title: "원격 주소로는 잇지 못해 이름이 같은 것을 이었습니다. 다른 것일 수 있습니다",
          note: "이름으로 이음",
        },
      ],
      ["other", { title: null, note: "이은 방법을 알 수 없음" }],
      ["demo-new" as LinkedBy, { title: null, note: "이은 방법을 알 수 없음" }],
      ["constructor" as LinkedBy, { title: null, note: "이은 방법을 알 수 없음" }],
      // 컨테이너가 있는데 이은 방법이 없는 맞지 않는 값입니다.
      [null, { title: null, note: "이은 방법을 알 수 없음" }],
    ];
    expect(words.map(([linkedBy]) => linkText(linkedBy))).toEqual(words.map(([, text]) => text));
  });

  // Rust 시험 a_row_adds_the_commit_and_the_partial_words_only_when_known과 근원의 낱말(이미지 라벨, 이미지 꼬리표, 서버 폴더, 도는 것과 다를 수 있음)이 같습니다.
  it("writes the commit with its source", () => {
    const commit = (
      source: CommitSource,
      value: string | null,
      partial = false,
    ): DeployedCommit => ({
      value,
      source,
      partial,
    });
    expect(commitCell(commit("image-label", full("4f2a9c1")))).toEqual({
      code: { short: "4f2a9c1", full: full("4f2a9c1") },
      label: "이미지 라벨",
      title: null,
      partial: false,
      below: null,
    });
    expect(commitCell(commit("image-tag", full("81c07de")))).toEqual({
      code: { short: "81c07de", full: full("81c07de") },
      label: "이미지 꼬리표",
      title: null,
      partial: false,
      below: null,
    });
    expect(commitCell(commit("server-folder", full("9e0d511")))).toEqual({
      code: { short: "9e0d511", full: full("9e0d511") },
      label: "서버 폴더",
      title: null,
      partial: false,
      below: {
        text: "도는 것과 다를 수 있음",
        title: "서버의 저장소 폴더에 끌어온 커밋입니다. 컨테이너가 도는 것과 다를 수 있습니다",
      },
    });
    expect(commitCell(commit("image-label", full("4f2a9c1"), true)).partial).toBe(true);
    expect(commitCell(commit("mixed", null))).toEqual({
      code: null,
      label: "컨테이너마다 다름",
      title: null,
      partial: false,
      below: null,
    });
    // 일부 컨테이너에서만 읽었다는 표시는 근원과 상관없이 붙습니다.
    expect(commitCell(commit("mixed", null, true)).partial).toBe(true);
    expect(commitCell(commit("unknown", null))).toEqual({
      code: null,
      label: "알 수 없음",
      title:
        "이미지에 커밋 라벨이나 커밋 꼴의 꼬리표가 없고, 같은 저장소로 확인된 서버 폴더도 없습니다",
      partial: false,
      below: null,
    });
    // 표에 없는 낱말과 커밋이 없는 표의 근원은 title 없이 알 수 없음입니다.
    const unknownCell = {
      code: null,
      label: "알 수 없음",
      title: null,
      partial: false,
      below: null,
    };
    expect([
      commitCell(commit("demo-new" as CommitSource, full("4f2a9c1"))),
      commitCell(commit("constructor" as CommitSource, full("4f2a9c1"))),
      commitCell(commit("image-label", null)),
      commitCell(commit("server-folder", null)),
    ]).toEqual([unknownCell, unknownCell, unknownCell, unknownCell]);
  });

  it("writes a container line from its status, health and restarts", () => {
    const lines: [Partial<DeployedContainer>, CommitSource, string][] = [
      [{}, "image-label", "도는 중 · 상태 확인 통과"],
      [{ restarts: 2 }, "image-label", "도는 중 · 상태 확인 통과 · 다시 시작 2번"],
      [{ restarts: 7 }, "image-label", "도는 중 · 상태 확인 통과 · 다시 시작 7번"],
      [{ restarts: null }, "image-label", "도는 중 · 상태 확인 통과 · 다시 시작 수 모름"],
      [{ health: "none" }, "image-label", "도는 중"],
      [{ health: "starting" }, "image-label", "도는 중 · 상태 확인 중"],
      [{ health: "unhealthy" }, "image-label", "도는 중 · 상태 확인 실패"],
      [{ health: "other" }, "image-label", "도는 중 · 상태 확인: 알 수 없음"],
      [{ health: "demo-new" as ContainerHealth }, "image-label", "도는 중 · 상태 확인: 알 수 없음"],
      [
        { health: "constructor" as ContainerHealth },
        "image-label",
        "도는 중 · 상태 확인: 알 수 없음",
      ],
      [
        { status: "restarting", health: "none", restarts: 3 },
        "image-label",
        "다시 시작을 되풀이함 · 다시 시작 3번",
      ],
      [{ status: "exited", health: "none", exitCode: 0 }, "image-label", "멈춤 (종료 코드 0)"],
      [
        { status: "exited", health: "none", exitCode: 137 },
        "image-label",
        "오류로 멈춤 (종료 코드 137)",
      ],
      [
        { status: "exited", health: "none", exitCode: null },
        "image-label",
        "멈춤 (종료 코드 모름)",
      ],
      // 상태 확인 통과·중·알 수 없음은 도는 컨테이너에만 붙고, 실패는 어느 상태에든 붙습니다.
      [{ status: "exited", health: "healthy", exitCode: 0 }, "image-label", "멈춤 (종료 코드 0)"],
      [{ status: "exited", health: "starting", exitCode: 0 }, "image-label", "멈춤 (종료 코드 0)"],
      [{ status: "exited", health: "other", exitCode: 0 }, "image-label", "멈춤 (종료 코드 0)"],
      [
        { status: "exited", health: "unhealthy", exitCode: 1 },
        "image-label",
        "오류로 멈춤 (종료 코드 1) · 상태 확인 실패",
      ],
      [{ status: "dead", health: "none" }, "image-label", "죽은 상태"],
      [{ status: "created", health: "none" }, "image-label", "만들어 둠"],
      [{ status: "paused", health: "none" }, "image-label", "잠시 멈춤"],
      [{ status: "removing", health: "none" }, "image-label", "지우는 중"],
      [{ status: "other", health: "none" }, "image-label", "상태: 알 수 없음"],
      [
        { status: "demo-new" as ContainerStatus, health: "none" },
        "image-label",
        "상태: 알 수 없음",
      ],
      [
        { status: "constructor" as ContainerStatus, health: "none" },
        "image-label",
        "상태: 알 수 없음",
      ],
      // 커밋은 근원이 mixed일 때만 맨 뒤에 붙습니다.
      [{}, "mixed", "도는 중 · 상태 확인 통과 · 4f2a9c1"],
      [{ restarts: 2 }, "mixed", "도는 중 · 상태 확인 통과 · 다시 시작 2번 · 4f2a9c1"],
      [{ commit: null }, "mixed", "도는 중 · 상태 확인 통과 · 커밋 모름"],
      [{}, "server-folder", "도는 중 · 상태 확인 통과"],
    ];
    expect(
      lines.map(([overrides, source]) => containerText(deployedContainer(overrides), source)),
    ).toEqual(lines.map(([, , text]) => text));
  });

  it("makes the dot green only for a running healthy container under the restart alert", () => {
    const statuses: ContainerStatus[] = [
      "created",
      "running",
      "paused",
      "restarting",
      "removing",
      "exited",
      "dead",
      "other",
      "demo-new" as ContainerStatus,
    ];
    const healths: ContainerHealth[] = [
      "none",
      "starting",
      "healthy",
      "unhealthy",
      "other",
      "demo-new" as ContainerHealth,
    ];
    const green: string[] = [];
    for (const status of statuses) {
      for (const health of healths) {
        for (const restarts of [null, 0, 4, 5]) {
          for (const exitCode of [null, 0, 137]) {
            const container = deployedContainer({ status, health, restarts, exitCode });
            const tone = dotTone(container, undefined);
            if (tone === "ok") green.push(`${status} ${health} ${restarts} ${exitCode}`);
            else expect(tone).toBe("neutral");
            expect(isGreenContainer(container)).toBe(tone === "ok");
            // 그 컨테이너의 결과가 있으면 늘 그 등급의 색입니다.
            expect(dotTone(container, finding({ severity: "urgent" }))).toBe("urgent");
          }
        }
      }
    }
    expect(green).toEqual([
      "running none 0 null",
      "running none 0 0",
      "running none 0 137",
      "running none 4 null",
      "running none 4 0",
      "running none 4 137",
      "running healthy 0 null",
      "running healthy 0 0",
      "running healthy 0 137",
      "running healthy 4 null",
      "running healthy 4 0",
      "running healthy 4 137",
    ]);
  });

  it("writes the container title from the image and the service it knows", () => {
    expect(containerTitle(deployedContainer())).toBe(
      "이미지 ghcr.io/demo/demo-blog:latest · 서비스 web",
    );
    expect(containerTitle(deployedContainer({ service: null }))).toBe(
      "이미지 ghcr.io/demo/demo-blog:latest",
    );
    expect(containerTitle(deployedContainer({ image: null }))).toBe("서비스 web");
    expect(containerTitle(deployedContainer({ image: null, service: null }))).toBeNull();
  });
  // Rust 시험 compare_text_follows_the_screen_table과 같은 서른 줄을 같은 입력으로 못 박습니다. missing-commit만 Rust 글이 아래 줄까지 잇습니다.
  it("writes the compare text of the text output table", () => {
    const rows: [DeployCompare, string][] = [
      [compareOf("same", null, "main", "a1b2c3d", 0, 0), "같음 (main a1b2c3d)"],
      [compareOf("same", null, null, "a1b2c3d", 0, 0), "같음 (a1b2c3d)"],
      [compareOf("same", null, "main", null, 0, 0), "같음 (main)"],
      [compareOf("same", null, null, null, 0, 0), "같음"],
      [compareOf("behind", null, "main", "a1b2c3d", 3, 0), "3커밋 뒤 (main a1b2c3d)"],
      [compareOf("behind", null, "main", "a1b2c3d", null, 0), "뒤처짐 (main a1b2c3d)"],
      [compareOf("ahead", null, "main", "a1b2c3d", 0, 2), "2커밋 앞 (main a1b2c3d)"],
      [compareOf("ahead", null, "main", "a1b2c3d", 0, null), "앞섬 (main a1b2c3d)"],
      [compareOf("diverged", null, "main", "a1b2c3d", 3, 2), "갈라짐 (main a1b2c3d · 앞 2, 뒤 3)"],
      [compareOf("diverged", null, "main", "a1b2c3d", null, 2), "갈라짐 (main a1b2c3d)"],
      [compareOf("diverged", null, null, null, 3, 2), "갈라짐 (앞 2, 뒤 3)"],
      [compareOf("diverged", null, null, null, 3, null), "갈라짐"],
      [
        compareOf("missing-commit", null, "main", "a1b2c3d", null, null),
        "system-ops를 켠 장비에 없는 커밋 (main a1b2c3d). 받아 온 뒤 다시 점검하세요",
      ],
      [
        compareOf("missing-commit", null, "main", null, null, null),
        "system-ops를 켠 장비에 없는 커밋 (main). 받아 온 뒤 다시 점검하세요",
      ],
      [
        compareOf("missing-commit", null, null, null, null, null),
        "system-ops를 켠 장비에 없는 커밋. 받아 온 뒤 다시 점검하세요",
      ],
      [
        compareOf("not-comparable", "no-folder", "main", "a1b2c3d", null, null),
        "견줄 수 없음 (system-ops를 켠 장비에 폴더 없음)",
      ],
      [
        compareOf("not-comparable", "no-base", null, null, null, null),
        "견줄 수 없음 (기준 가지 없음)",
      ],
      [
        compareOf("not-comparable", "not-read", null, null, null, null),
        "견줄 수 없음 (이번 점검에서 프로젝트를 읽지 못함)",
      ],
      [
        compareOf("not-comparable", "ambiguous", null, null, null, null),
        "견줄 수 없음 (짧은 커밋이 여럿에 맞음)",
      ],
      [
        compareOf("not-comparable", "shallow", null, null, null, null),
        "견줄 수 없음 (system-ops를 켠 장비의 저장소가 얕은 복제)",
      ],
      [compareOf("not-comparable", null, null, null, null, null), "견줄 수 없음"],
      [compareOf("not-comparable", "other", null, null, null, null), "견줄 수 없음"],
      [compareOf("not-comparable", "no-commit", null, null, null, null), "견줄 수 없음"],
      [
        compareOf("unknown", "no-commit", null, null, null, null),
        "알 수 없음 (반영된 커밋을 알 수 없음)",
      ],
      [
        compareOf("unknown", "mixed-commits", null, null, null, null),
        "알 수 없음 (컨테이너마다 커밋이 다름)",
      ],
      [
        compareOf("unknown", "git-failed", null, null, null, null),
        "알 수 없음 (system-ops를 켠 장비의 git이 답하지 못함)",
      ],
      [
        compareOf("unknown", "folder-unread", null, null, null, null),
        "알 수 없음 (서버 폴더를 읽지 못함)",
      ],
      [compareOf("unknown", null, "main", "a1b2c3d", null, null), "알 수 없음"],
      [compareOf("unknown", "other", "main", "a1b2c3d", null, null), "알 수 없음"],
      [compareOf("unknown", "no-folder", "main", "a1b2c3d", null, null), "알 수 없음"],
      // 아래는 Rust가 내지 않아 화면만 보는 줄입니다. 표에 없는 낱말과 객체가 이미 지닌 이름입니다.
      [
        compareOf("not-comparable", "demo-new" as CompareReason, null, null, null, null),
        "견줄 수 없음",
      ],
      [
        compareOf("not-comparable", "constructor" as CompareReason, null, null, null, null),
        "견줄 수 없음",
      ],
      [compareOf("unknown", "constructor" as CompareReason, null, null, null, null), "알 수 없음"],
      [compareOf("demo-new" as CompareResult, null, "main", "a1b2c3d", 3, 2), "알 수 없음"],
      [compareOf("constructor" as CompareResult, null, "main", "a1b2c3d", 3, 2), "알 수 없음"],
      [
        compareOf("not-comparable", "__proto__" as CompareReason, null, null, null, null),
        "견줄 수 없음",
      ],
      [compareOf("unknown", "__proto__" as CompareReason, null, null, null, null), "알 수 없음"],
      [compareOf("__proto__" as CompareResult, null, "main", "a1b2c3d", 3, 2), "알 수 없음"],
    ];
    const text = (compare: DeployCompare) => {
      const cell = compareCell(compare);
      return compare.result === "missing-commit"
        ? `${cell.head}${cell.rest}. ${cell.below}`
        : `${cell.head}${cell.rest}`;
    };
    expect(rows.map(([compare]) => text(compare))).toEqual(rows.map(([, expected]) => expected));
    // 앞 낱말은 배지와 서비스 칸이 따로 씁니다.
    expect(rows.map(([compare]) => compareCell(compare).head)).toEqual([
      "같음",
      "같음",
      "같음",
      "같음",
      "3커밋 뒤",
      "뒤처짐",
      "2커밋 앞",
      "앞섬",
      "갈라짐",
      "갈라짐",
      "갈라짐",
      "갈라짐",
      "system-ops를 켠 장비에 없는 커밋",
      "system-ops를 켠 장비에 없는 커밋",
      "system-ops를 켠 장비에 없는 커밋",
      "견줄 수 없음",
      "견줄 수 없음",
      "견줄 수 없음",
      "견줄 수 없음",
      "견줄 수 없음",
      "견줄 수 없음",
      "견줄 수 없음",
      "견줄 수 없음",
      "알 수 없음",
      "알 수 없음",
      "알 수 없음",
      "알 수 없음",
      "알 수 없음",
      "알 수 없음",
      "알 수 없음",
      "견줄 수 없음",
      "견줄 수 없음",
      "알 수 없음",
      "알 수 없음",
      "알 수 없음",
      "견줄 수 없음",
      "알 수 없음",
      "알 수 없음",
    ]);
    // 배지가 될 수 있는 것은 뒤·앞·갈라짐, 초록이 될 수 있는 것은 같음뿐입니다.
    expect(
      rows.map(([compare]) => {
        const cell = compareCell(compare);
        return `${compare.result} ${cell.mismatchable} ${cell.same}`;
      }),
    ).toEqual([
      "same false true",
      "same false true",
      "same false true",
      "same false true",
      "behind true false",
      "behind true false",
      "ahead true false",
      "ahead true false",
      "diverged true false",
      "diverged true false",
      "diverged true false",
      "diverged true false",
      "missing-commit false false",
      "missing-commit false false",
      "missing-commit false false",
      "not-comparable false false",
      "not-comparable false false",
      "not-comparable false false",
      "not-comparable false false",
      "not-comparable false false",
      "not-comparable false false",
      "not-comparable false false",
      "not-comparable false false",
      "unknown false false",
      "unknown false false",
      "unknown false false",
      "unknown false false",
      "unknown false false",
      "unknown false false",
      "unknown false false",
      "not-comparable false false",
      "not-comparable false false",
      "unknown false false",
      "demo-new false false",
      "constructor false false",
      "not-comparable false false",
      "unknown false false",
      "__proto__ false false",
    ]);
  });

  it("adds the line under the compare text only where the table says", () => {
    const rows: [DeployCompare, string | null][] = [
      [
        compareOf("missing-commit", null, "main", "a1b2c3d", null, null),
        "받아 온 뒤 다시 점검하세요",
      ],
      // [Q2] 폴더를 적으라는 아래 줄은 Q2의 답에 따라 글이 바뀔 수 있는 자리입니다.
      [
        compareOf("not-comparable", "no-folder", "main", "a1b2c3d", null, null),
        "등록 화면의 프로젝트 수정에서 폴더를 적으면 견줍니다",
      ],
      [
        compareOf("not-comparable", "no-base", null, null, null, null),
        "프로젝트에 기준 가지를 적으면 견줍니다",
      ],
      [compareOf("not-comparable", "not-read", null, null, null, null), null],
      [compareOf("not-comparable", "shallow", null, null, null, null), null],
      [compareOf("not-comparable", "constructor" as CompareReason, null, null, null, null), null],
      // 까닭은 견주지 못한 끝(not-comparable)일 때만 아래 줄을 정합니다.
      [compareOf("unknown", "no-folder", "main", "a1b2c3d", null, null), null],
      [compareOf("unknown", "no-base", null, null, null, null), null],
      [compareOf("unknown", "no-commit", null, null, null, null), null],
      [compareOf("same", null, "main", "a1b2c3d", 0, 0), null],
      [compareOf("behind", null, "main", "a1b2c3d", 3, 0), null],
      [compareOf("diverged", null, "main", "a1b2c3d", 3, 2), null],
      [compareOf("demo-new" as CompareResult, "no-folder", "main", "a1b2c3d", null, null), null],
    ];
    expect(rows.map(([compare]) => compareCell(compare).below)).toEqual(
      rows.map(([, below]) => below),
    );
    // 표에 없는 result는 앞 낱말만 있고 뒤 글이 없습니다.
    expect(
      compareCell(compareOf("demo-new" as CompareResult, null, "main", "a1b2c3d", 3, 2)),
    ).toEqual({
      head: "알 수 없음",
      rest: "",
      below: null,
      mismatchable: false,
      same: false,
    });
  });

  it("adds the fetch age or the moved base only when the head matches", () => {
    // 같은 보고서의 프로젝트 줄입니다. 기본은 기준 가지를 원격에서 읽었고 머리가 견준 커밋과 같습니다.
    const read = (git: Partial<GitSummary>) =>
      project({
        name: "demo-blog",
        git: {
          branch: "main",
          head: "a1b2c3d",
          remotes: [],
          lastCommitAt: null,
          from: "remoteBase",
          fetchedAt: "2026-11-27T01:03:13Z",
          ...git,
        },
      });
    const behind = compareOf("behind", null, "main", "a1b2c3d", 3, 0);
    const none = { stale: null, changed: false };
    expect(baseNote(behind, read({}), NOW)).toEqual({ stale: "받아 둔 지 15일", changed: false });
    expect(baseNote(behind, read({ fetchedAt: null }), NOW)).toEqual({
      stale: "받아 온 때를 알 수 없음",
      changed: false,
    });
    expect(baseNote(behind, read({ fetchedAt: "2026-12-10T01:03:13Z" }), NOW)).toEqual(none);
    // 받아 온 때는 기준 가지를 원격에서 읽었을 때만 봅니다.
    expect(baseNote(behind, read({ from: "localBase" }), NOW)).toEqual(none);
    expect(baseNote(behind, read({ head: "9e0d511" }), NOW)).toEqual({
      stale: null,
      changed: true,
    });
    expect(
      baseNote(
        compareOf("missing-commit", null, "main", "a1b2c3d", null, null),
        read({ head: "9e0d511" }),
        NOW,
      ),
    ).toEqual({ stale: null, changed: true });
    expect(baseNote(compareOf("same", null, "main", "a1b2c3d", 0, 0), read({}), NOW)).toEqual({
      stale: "받아 둔 지 15일",
      changed: false,
    });
    // 프로젝트 줄이 없거나 git이 없거나 두 글 가운데 하나가 없으면 둘 다 붙이지 않습니다.
    expect(baseNote(behind, undefined, NOW)).toEqual(none);
    expect(baseNote(behind, project({ name: "demo-blog", git: null }), NOW)).toEqual(none);
    expect(baseNote(behind, read({ head: null }), NOW)).toEqual(none);
    expect(baseNote(compareOf("behind", null, "main", null, 3, 0), read({}), NOW)).toEqual(none);
    // 견주지 못한 끝은 보지 않습니다.
    expect(
      baseNote(compareOf("not-comparable", "no-base", null, "a1b2c3d", null, null), read({}), NOW),
    ).toEqual(none);
    expect(
      baseNote(
        compareOf("unknown", "no-commit", null, "a1b2c3d", null, null),
        read({ head: "9e0d511" }),
        NOW,
      ),
    ).toEqual(none);
  });

  it("paints the same result green only for a full image answer on a server without unsorted bundles", () => {
    const same = compareOf("same", null, "main", "a1b2c3d", 0, 0);
    const sources: CommitSource[] = [
      "image-label",
      "image-tag",
      "server-folder",
      "mixed",
      "unknown",
    ];
    const green: string[] = [];
    for (const source of sources) {
      for (const partial of [false, true]) {
        for (const unsorted of [0, 1]) {
          const row = deployedProject({
            commit: { value: full("4f2a9c1"), source, partial },
            compare: same,
          });
          if (isGreenSame(row, deploySection({ unsorted, projects: [row] }))) {
            green.push(`${source} ${partial} ${unsorted}`);
          }
        }
      }
    }
    expect(green).toEqual(["image-label false 0", "image-tag false 0"]);
    // 맞지 않는 값과 지난 줄, 같음이 아닌 끝은 초록이 되지 않습니다.
    const clean = deploySection({ unsorted: 0 });
    expect([
      isGreenSame(deployedProject({ compare: same }), clean),
      isGreenSame(deployedProject({ compare: same, lastSeenAt: "2026-12-10T01:00:13Z" }), clean),
      isGreenSame(deployedProject({ compare: same, linkedBy: null }), clean),
      isGreenSame(
        deployedProject({
          compare: same,
          commit: { value: null, source: "image-label", partial: false },
        }),
        clean,
      ),
      isGreenSame(deployedProject(), clean),
      isGreenSame(
        deployedProject({
          compare: compareOf("demo-new" as CompareResult, null, "main", "a1b2c3d", 0, 0),
        }),
        clean,
      ),
      // 이은 방법은 있는데 컨테이너가 없는 줄은 컨테이너 칸이 알 수 없음이라 초록이 되지 않습니다.
      isGreenSame(deployedProject({ compare: same, containers: [] }), clean),
    ]).toEqual([true, false, false, false, false, false, false]);
  });

  it("tells a stale row by comparing the two times", () => {
    // 칸을 다 읽은 때는 2026-12-12T01:00:13Z입니다.
    const deploy = deploySection();
    const seen = (lastSeenAt: string | null) => isStaleRow(deploy, deployedProject({ lastSeenAt }));
    expect([
      seen("2026-12-12T01:00:13Z"),
      seen("2026-12-12T10:00:13+09:00"),
      seen("2026-12-12T01:02:00Z"),
      seen("2026-12-10T01:00:13Z"),
      seen(null),
      seen("demo-not-a-time"),
    ]).toEqual([false, false, false, true, true, true]);
    // 다 읽은 때를 모르면 이어진 줄은 모두 지난 줄입니다.
    expect(isStaleRow(deploySection({ readAt: null }), deployedProject())).toBe(true);
    expect(isStaleRow(deploySection({ readAt: "demo-not-a-time" }), deployedProject())).toBe(true);
    // 못 찾은 줄은 지난 줄이 아닙니다.
    expect(isStaleRow(deploy, missingProject())).toBe(false);
    expect(isStaleRow(deploy, missingProject({ lastSeenAt: "2026-12-10T01:00:13Z" }))).toBe(false);
    // 이은 방법이 없는데 컨테이너가 있는 맞지 않는 값은 이어진 줄로 보고 때를 견줍니다.
    const odd = deployedProject({ linkedBy: null, lastSeenAt: "2026-12-10T01:00:13Z" });
    expect([
      isLinkedRow(odd),
      isLinkedRow(deployedProject({ containers: [] })),
      isLinkedRow(missingProject()),
    ]).toEqual([true, true, false]);
    expect(isStaleRow(deploy, odd)).toBe(true);
  });

  it("attaches a finding only to the row of the same name on the same server", () => {
    const rows = deployRows(
      deploySection({ projects: [deployedProject(), missingProject()] }),
      [projectView({ name: "demo-api", deployed: "demo-home" })],
      "demo-home",
    );
    const a = deployFinding("mismatch", "demo-blog");
    const b = deployFinding("container", "demo-blog/demo-blog-web-1", { severity: "urgent" });
    const c = deployFinding("container", "demo-blog/demo-blog-old-1");
    const d = deployFinding("gone", "demo-wiki");
    const e = deployFinding("gone", "demo-blog", { severity: "low" });
    const f = deployFinding("repo-token", "demo-blog", { severity: "urgent" });
    const g = finding({
      id: "deploy.later:demo-home/demo-blog",
      menu: "program",
      category: "deploy",
      scope: "personal",
      host: "demo-home",
      project: "demo-blog",
    });
    const h = deployFinding("mismatch", "demo-wiki");
    const i = deployFinding("mismatch", "demo-blog-old");
    const j = deployFinding("gone", "demo-api");
    const k = deployFinding("mismatch", "demo-blog", {}, "demo-nas");
    const l = finding({
      id: "program.outdated:demo-home/node",
      menu: "program",
      host: "demo-home",
      project: null,
    });
    // 다른 서버의 결과(k)와 프로그램 결과(l)는 어디에도 없습니다.
    expect(placeFindings([l, k, j, i, h, g, f, e, d, c, b, a], "demo-home", rows)).toEqual({
      rows: new Map([
        [
          "demo-blog",
          {
            mismatch: a,
            gone: null,
            containers: new Map([["demo-blog-web-1", b]]),
            underName: [f, c, g, e],
          },
        ],
        ["demo-wiki", { mismatch: null, gone: d, containers: new Map(), underName: [] }],
      ]),
      unmatched: [j, i, h],
    });
    expect([
      mismatchId("demo-home", "demo-blog"),
      goneId("demo-home", "demo-blog"),
      repoTokenId("demo-home", "demo-blog"),
      containerId("demo-home", "demo-blog", "demo-blog-web-1"),
    ]).toEqual([
      "deploy.mismatch:demo-home/demo-blog",
      "deploy.gone:demo-home/demo-blog",
      "deploy.repo-token:demo-home/demo-blog",
      "deploy.container:demo-home/demo-blog/demo-blog-web-1",
    ]);
  });

  it("keeps a second finding for a filled spot under the name and an id without a colon apart", () => {
    const rows = deployRows(
      deploySection({ projects: [deployedProject(), missingProject()] }),
      [],
      "demo-home",
    );
    // 같은 자리(mismatch, gone, 같은 컨테이너)에 오는 둘째 결과입니다. 등급을 달리해 이름 아래의 차례를 정합니다.
    const mismatch = deployFinding("mismatch", "demo-blog", { severity: "urgent" });
    const mismatch2 = deployFinding("mismatch", "demo-blog", { severity: "low" });
    const gone = deployFinding("gone", "demo-wiki", { severity: "urgent" });
    const gone2 = deployFinding("gone", "demo-wiki", { severity: "low" });
    const web = deployFinding("container", "demo-blog/demo-blog-web-1", { severity: "urgent" });
    const web2 = deployFinding("container", "demo-blog/demo-blog-web-1", { severity: "medium" });
    // deploy. 뒤에 ":"가 없어 붙일 줄을 모릅니다.
    const bare = finding({
      id: "deploy.later",
      menu: "program",
      category: "deploy",
      scope: "personal",
      host: "demo-home",
      project: null,
    });
    expect(
      placeFindings([mismatch, gone, web, bare, mismatch2, gone2, web2], "demo-home", rows),
    ).toEqual({
      rows: new Map([
        [
          "demo-blog",
          {
            mismatch,
            gone: null,
            containers: new Map([["demo-blog-web-1", web]]),
            underName: [web2, mismatch2],
          },
        ],
        ["demo-wiki", { mismatch: null, gone, containers: new Map(), underName: [gone2] }],
      ]),
      unmatched: [bare],
    });
  });

  it("judges the deployed things apart from the device section", () => {
    const home = (overrides: Partial<DeviceSection>) =>
      deviceSection({ name: "demo-home", ...overrides });
    const fresh = deploySection();
    const denied = deploySection({ state: "no-permission", readAt: null });
    const cut = deploySection({ state: "cut", readAt: "2026-12-10T01:00:13Z" });
    expect(deployLook(home({}))).toEqual({ kind: "not-asked" });
    expect(deployLook(home({ deploy: fresh }))).toEqual({
      kind: "fresh",
      deploy: fresh,
      readAt: "2026-12-12T01:00:13Z",
    });
    expect(deployLook(home({ deploy: denied }))).toEqual({
      kind: "missed",
      deploy: denied,
      reason: "그 계정으로는 docker를 쓸 권한이 없습니다.",
      last: null,
    });
    expect(deployLook(home({ deploy: cut }))).toEqual({
      kind: "missed",
      deploy: cut,
      reason: "답이 중간에 끊겨 다 읽지 못했습니다.",
      last: "2026-12-10T01:00:13Z",
    });
    // 받아 주는 낱말, 표에 없는 낱말, read인데 다 읽은 때가 없는 맞지 않는 값은 까닭을 모르는 것입니다.
    const odd = [
      deploySection({ state: "unknown", readAt: null }),
      deploySection({ state: "demo-new" as DeployState, readAt: null }),
      deploySection({ state: "constructor" as DeployState, readAt: null }),
      deploySection({ state: "read", readAt: null }),
    ];
    expect(odd.map((deploy) => deployLook(home({ deploy })))).toEqual(
      odd.map((deploy) => ({
        kind: "missed",
        deploy,
        reason: "읽지 못한 까닭을 알 수 없습니다.",
        last: null,
      })),
    );
    // 장비를 읽지 못한 구역은 떠 있는 것도 지난 값입니다.
    const timeout = deploySection({ state: "timeout", readAt: null });
    expect(deployLook(home({ state: "unreachable" }))).toEqual({
      kind: "kept",
      deploy: null,
      last: null,
    });
    expect(deployLook(home({ state: "unreachable", deploy: timeout }))).toEqual({
      kind: "kept",
      deploy: timeout,
      last: null,
    });
    expect(deployLook(home({ state: "unreachable", deploy: fresh }))).toEqual({
      kind: "kept",
      deploy: fresh,
      last: "2026-12-12T01:00:13Z",
    });
    expect(deployLook(home({ state: "unread", deploy: cut }))).toEqual({
      kind: "kept",
      deploy: cut,
      last: "2026-12-10T01:00:13Z",
    });
    expect(
      [
        home({}),
        home({ deploy: fresh }),
        home({ deploy: denied }),
        home({ deploy: cut }),
        home({ state: "unreachable" }),
        home({ state: "unreachable", deploy: fresh }),
      ].map((section) => lastReadAtOf(deployLook(section))),
    ).toEqual([null, null, null, "2026-12-10T01:00:13Z", null, "2026-12-12T01:00:13Z"]);
  });

  it("gives the first table and the second bundle one deploy from the look", () => {
    const fresh = deploySection();
    const cut = deploySection({ state: "cut", readAt: "2026-12-10T01:00:13Z" });
    const denied = deploySection({ state: "no-permission", readAt: null });
    const cases: [DeployLook, ReturnType<typeof deployTableOf>][] = [
      [{ kind: "not-asked" }, null],
      [
        { kind: "fresh", deploy: fresh, readAt: "2026-12-12T01:00:13Z" },
        { deploy: fresh, readAt: "2026-12-12T01:00:13Z", fresh: true },
      ],
      [
        {
          kind: "missed",
          deploy: cut,
          reason: "답이 중간에 끊겨 다 읽지 못했습니다.",
          last: "2026-12-10T01:00:13Z",
        },
        { deploy: cut, readAt: "2026-12-10T01:00:13Z", fresh: false },
      ],
      [
        {
          kind: "missed",
          deploy: denied,
          reason: "그 계정으로는 docker를 쓸 권한이 없습니다.",
          last: null,
        },
        null,
      ],
      [
        { kind: "kept", deploy: cut, last: "2026-12-10T01:00:13Z" },
        { deploy: cut, readAt: "2026-12-10T01:00:13Z", fresh: false },
      ],
      [{ kind: "kept", deploy: denied, last: null }, null],
      [{ kind: "kept", deploy: null, last: null }, null],
    ];
    expect(cases.map(([look]) => deployTableOf(look))).toEqual(cases.map(([, want]) => want));
  });

  it("orders the report rows before the config rows of this server", () => {
    const blog = deployedProject();
    const wiki = missingProject();
    // 이은 방법이 없는데 컨테이너가 있고, 다 읽은 때보다 앞서 본 줄입니다.
    const photos = deployedProject({
      name: "demo-photos",
      linkedBy: null,
      lastSeenAt: "2026-12-10T01:00:13Z",
    });
    const deploy = deploySection({ projects: [blog, wiki, photos] });
    expect(
      deployRows(
        deploy,
        [
          projectView({ name: "demo-blog", deployed: "demo-home" }),
          projectView({
            name: "demo-shop",
            deployed: "demo-home",
            blocked: "원격 주소가 없습니다",
          }),
          projectView({ name: "demo-api", deployed: "demo-home" }),
        ],
        "demo-home",
      ),
    ).toEqual([
      { kind: "linked", project: blog, stale: false },
      { kind: "missing", project: wiki },
      { kind: "linked", project: photos, stale: true },
      { kind: "blocked", name: "demo-shop" },
      { kind: "pending", name: "demo-api" },
    ]);
    // 다른 서버에 떠 있다고 적은 것과 떠 있는 곳을 적지 않은 것은 줄이 되지 않습니다.
    expect(
      deployRows(
        deploy,
        [
          projectView({ name: "demo-api", deployed: "demo-nas" }),
          projectView({ name: "demo-shop" }),
        ],
        "demo-home",
      ),
    ).toEqual([
      { kind: "linked", project: blog, stale: false },
      { kind: "missing", project: wiki },
      { kind: "linked", project: photos, stale: true },
    ]);
    expect(
      deployRows(deploySection({ projects: [] }), [projectView({ name: "demo-api" })], "demo-home"),
    ).toEqual([]);
  });

  it("writes the row sentences and the lines above the table", () => {
    const clean = deploySection({ unsorted: 0 });
    const unsorted = deploySection({ unsorted: 1 });
    const seen = missingProject({ lastSeenAt: "2026-12-09T01:00:13Z" });
    // [Q1] 못 찾은 줄의 뒷문장은 등록하지 않은 것 묶음을 가리킵니다.
    expect([
      missingSentence(missingProject(), clean, false, NOW),
      missingSentence(missingProject(), unsorted, false, NOW),
      missingSentence(seen, clean, false, NOW),
      missingSentence(seen, unsorted, true, NOW),
      missingSentence(missingProject({ lastSeenAt: "demo-not-a-time" }), clean, false, NOW),
      missingSentence(missingProject(), clean, true, NOW),
    ]).toEqual([
      '이 서버에서 찾지 못했습니다. 아래 "등록하지 않은 것"에 있는지 보세요.',
      '서버의 답을 다 읽지 못해 찾지 못했을 수 있습니다. 아래 "등록하지 않은 것"에 있는지 보세요.',
      '이 서버에서 찾지 못했습니다 (마지막으로 본 때: 3일 전). 아래 "등록하지 않은 것"에 있는지 보세요.',
      '원격 주소가 없어 이름으로만 찾습니다. 서버의 답을 다 읽지 못해 찾지 못했을 수 있습니다 (마지막으로 본 때: 3일 전). 아래 "등록하지 않은 것"에 있는지 보세요.',
      '이 서버에서 찾지 못했습니다. 아래 "등록하지 않은 것"에 있는지 보세요.',
      '원격 주소가 없어 이름으로만 찾습니다. 이 서버에서 찾지 못했습니다. 아래 "등록하지 않은 것"에 있는지 보세요.',
    ]);
    expect([
      staleRowNote(deployedProject({ lastSeenAt: "2026-12-10T01:00:13Z" }), NOW),
      staleRowNote(deployedProject({ lastSeenAt: null }), NOW),
      staleRowNote(deployedProject({ lastSeenAt: "demo-not-a-time" }), NOW),
    ]).toEqual([
      "서버의 답을 다 읽지 못해 찾지 못했을 수 있습니다 (마지막으로 본 때: 2일 전)",
      "서버의 답을 다 읽지 못해 찾지 못했을 수 있습니다 (마지막으로 본 때: 알 수 없음)",
      "서버의 답을 다 읽지 못해 찾지 못했을 수 있습니다 (마지막으로 본 때: 알 수 없음)",
    ]);
    expect([
      folderText({ path: "~/dev/demo-blog", branch: "main" }),
      folderText({ path: "/srv/demo-blog", branch: null }),
    ]).toEqual(["서버 폴더 ~/dev/demo-blog (main)", "서버 폴더 /srv/demo-blog"]);
    expect([unsortedLine(1), unsortedLine(3)]).toEqual([
      "어느 프로젝트의 것인지 가르지 못한 묶음이 1개 있습니다. 아래 줄의 답이 그 프로젝트의 전부가 아닐 수 있습니다.",
      "어느 프로젝트의 것인지 가르지 못한 묶음이 3개 있습니다. 아래 줄의 답이 그 프로젝트의 전부가 아닐 수 있습니다.",
    ]);
    expect([PENDING_TEXT, BLOCKED_TEXT, NO_ROWS_NOTE, NO_CONTAINERS_LINE]).toEqual([
      "아직 읽지 않았습니다. 점검하면 보입니다.",
      "막힌 프로젝트라 읽지 않습니다. 까닭은 등록 화면에 있습니다.",
      "이 서버에 떠 있다고 적은 프로젝트가 없습니다. 등록 화면의 프로젝트 수정에서 떠 있는 곳을 이 서버로 적으세요.",
      "이 서버에 떠 있는 컨테이너가 없습니다.",
    ]);
  });

  // Rust 시험 the_carried_note_goes_once_at_the_end_of_the_evidence, a_carried_deploy_finding_ends_with_the_carried_mark와 같은 글을 못 박습니다.
  it("knows a carried result by the note in its evidence", () => {
    expect(CARRIED_NOTE).toBe("이번 점검에서 확인하지 못해 지난 결과를 그대로 둡니다");
    const token = deployFinding("repo-token", "demo-blog", {
      evidence: ["서버 폴더 ~/dev/demo-blog"],
    });
    expect([
      isCarried(carried(token)),
      isCarried({
        ...token,
        evidence: [
          "이번 점검에서 확인하지 못해 지난 결과를 그대로 둡니다",
          "서버 폴더 ~/dev/demo-blog",
        ],
      }),
      isCarried(token),
      isCarried({ ...token, evidence: ["이번 점검에서 확인하지 못해 지난 결과를 그대로 둡니다."] }),
      isCarried({
        ...token,
        evidence: [
          "서버 폴더 ~/dev/demo-blog · 이번 점검에서 확인하지 못해 지난 결과를 그대로 둡니다",
        ],
      }),
    ]).toEqual([true, true, false, false, false]);
    expect([
      withCarried("서버 폴더의 원격 주소에 인증 정보가 들어 있음", carried(token)),
      withCarried("서버 폴더의 원격 주소에 인증 정보가 들어 있음", token),
    ]).toEqual([
      "서버 폴더의 원격 주소에 인증 정보가 들어 있음 (지난 결과)",
      "서버 폴더의 원격 주소에 인증 정보가 들어 있음",
    ]);
  });

  it("says there are no containers only when nothing at all was found or hidden", () => {
    const empty = (overrides: Partial<DeploySection> = {}) =>
      deploySection({
        unsorted: 0,
        withheld: 0,
        projects: [missingProject()],
        unregistered: [],
        ...overrides,
      });
    const none = (deploy: DeploySection, projects: ProjectView[] = []) =>
      noContainersAnywhere(deploy, deployRows(deploy, projects, "demo-home"));
    expect([
      none(empty()),
      none(empty({ projects: [] })),
      none(empty({ projects: [missingProject(), deployedProject({ containers: [] })] })),
      none(empty(), [
        projectView({ name: "demo-api", deployed: "demo-home", blocked: "원격 주소가 없습니다" }),
      ]),
      none(empty({ projects: [missingProject(), deployedProject()] })),
      // [Q1] 등록하지 않은 것이 보고서에 하나라도 있으면 컨테이너가 있는 것입니다.
      none(empty({ unregistered: [unregisteredDeploy()] })),
      none(empty({ withheld: 2 })),
      none(empty({ unsorted: 1 })),
      none(empty(), [projectView({ name: "demo-api", deployed: "demo-home" })]),
    ]).toEqual([true, true, true, true, false, false, false, false, false]);
  });

  it("counts the projects that can be linked on the server", () => {
    const home = deviceView({
      name: "demo-home",
      kind: "server",
      scope: "personal",
      ssh: "demo-home",
    });
    const here = (overrides: Partial<ProjectView> = {}) =>
      projectView({ name: "demo-blog", deployed: "demo-home", ...overrides });
    expect(hasLinkableProjects([], home)).toBe(false);
    expect(hasLinkableProjects([here()], home)).toBe(true);
    // 막힌 것, 구분이 다른 것, 다른 곳에 떠 있는 것, 떠 있는 곳을 적지 않은 것은 잇지 않습니다.
    expect(hasLinkableProjects([here({ blocked: "demo-reason" })], home)).toBe(false);
    expect(hasLinkableProjects([here({ scope: "company" })], home)).toBe(false);
    expect(hasLinkableProjects([here({ deployed: "demo-nas" })], home)).toBe(false);
    expect(hasLinkableProjects([here({ deployed: "container" })], home)).toBe(false);
    expect(hasLinkableProjects([projectView({ name: "demo-blog" })], home)).toBe(false);
    expect(
      hasLinkableProjects([here({ blocked: "demo-reason" }), here({ name: "demo-api" })], home),
    ).toBe(true);
    // 구분은 서버의 구분과 같아야 합니다.
    expect(hasLinkableProjects([here({ scope: "company" })], { ...home, scope: "company" })).toBe(
      true,
    );
  });

  it("says why an unsorted bundle was not read", () => {
    const cases: [UnreadReason, string][] = [
      ["no-git", "이 서버에서 git 명령을 찾지 못해 폴더를 읽지 못했습니다"],
      ["unsafe", "소유자가 다른 폴더라 git이 읽기를 거절했습니다"],
      ["failed", "폴더를 읽는 git 명령이 실패했습니다"],
      ["timeout", "시간 안에 폴더를 읽지 못했습니다"],
      ["dropped", "잇는 데 쓰는 값 일부를 읽지 못했습니다"],
      ["other", "읽지 못한 까닭을 알 수 없습니다"],
      ["demo-new" as UnreadReason, "읽지 못한 까닭을 알 수 없습니다"],
      ["constructor" as UnreadReason, "읽지 못한 까닭을 알 수 없습니다"],
    ];
    for (const [reason, text] of cases) {
      expect(unreadReasonText(reason), reason).toBe(text);
    }
  });

  // [Q1] git 원격 주소를 "주인/이름"(소문자)으로 줄입니다.
  // Rust src/repo_ref.rs의 every_spelling_of_one_repository_reads_the_same,
  // nested_paths_keep_the_first_segment_as_owner, addresses_without_an_owner_are_not_repositories와
  // 같은 주소에 같은 답을 냅니다.
  it("reads remotes like parse_remote", () => {
    const cases: [string, string | null][] = [
      ["git@example.com:Demo/Demo-Blog.git", "demo/demo-blog"],
      ["https://example.com/demo/demo-blog", "demo/demo-blog"],
      ["https://example.com/demo/demo-blog.git/", "demo/demo-blog"],
      ["ssh://git@example.com:2222/demo/demo-blog.git", "demo/demo-blog"],
      ["https://user:secret@example.com/demo/demo-blog.git", "demo/demo-blog"],
      ["demo-alias:demo/demo-blog.git", "demo/demo-blog"],
      ["https://git.example.com/team/sub/repo.git", "team/sub/repo"],
      ["", null],
      ["   ", null],
      ["/srv/git/demo.git", null],
      ["file:///srv/git/demo.git", null],
      ["https://example.com/", null],
      ["https://example.com/onlyone", null],
      ["demo-alias:onlyone", null],
    ];
    for (const [remote, repo] of cases) {
      expect(repoOf(remote), JSON.stringify(remote)).toBe(repo);
    }
  });

  // [Q1] 이 서버에 떠 있다고 적은 프로젝트와 같은 저장소의 후보는 그리지 않습니다.
  it("hides a candidate registered here under any spelling of its remote", () => {
    const shop = unregisteredDeploy();
    const here = (remote: string | undefined) =>
      projectView({ name: "demo-shop", deployed: "demo-home", remote });
    const cases: [string, UnregisteredDeploy, ProjectView[], boolean][] = [
      ["https in other case", shop, [here("https://github.com/Demo/Demo-Shop.git")], true],
      ["scp without .git", shop, [here("git@github.com:demo/demo-shop")], true],
      [
        "candidate in other case",
        unregisteredDeploy({ repo: "Demo/Demo-Shop" }),
        [here("git@github.com:demo/demo-shop.git")],
        true,
      ],
      [
        "written on another server",
        shop,
        [
          projectView({
            name: "demo-shop",
            deployed: "demo-nas",
            remote: "git@github.com:demo/demo-shop.git",
          }),
        ],
        false,
      ],
      [
        "deployed place not written",
        shop,
        [projectView({ name: "demo-shop", remote: "git@github.com:demo/demo-shop.git" })],
        false,
      ],
      [
        "candidate without repo",
        unregisteredDeploy({ repo: null, repoHost: null }),
        [here("git@github.com:demo/demo-shop.git")],
        false,
      ],
      ["project without remote", shop, [here(undefined)], false],
      ["unreadable remote", shop, [here("local")], false],
    ];
    for (const [label, row, projects, hidden] of cases) {
      expect(hiddenByRegistration(row, projects, "demo-home"), label).toBe(hidden);
    }

    // 가린 줄만 빠지고 나머지는 보고서 차례 그대로입니다.
    const deploy = deploySection({
      unregistered: [
        unregisteredDeploy({ name: "demo-cache", repo: null, repoHost: null, unread: "timeout" }),
        shop,
        unregisteredDeploy({ name: "demo-photos", repo: "demo/demo-photos" }),
      ],
    });
    const visible = visibleUnregistered(
      deploy,
      [here("https://github.com/Demo/Demo-Shop.git")],
      "demo-home",
    );
    expect(visible.map((row) => row.name)).toEqual(["demo-cache", "demo-photos"]);
  });

  // [Q1] 저장소 칸의 윗줄과 아래 줄입니다.
  // " (위쪽 폴더의 저장소)"는 Rust a_sub_folder_line_ends_with_the_parent_note와 같은 글입니다.
  it("writes the repository cell with the host, the parent mark and the notes", () => {
    // 아래 줄의 이름은 설정에 지금 있는 것만, sameRepoAs의 차례로 셉니다.
    const parent = unregisteredDeploy({
      name: "demo-photos",
      repo: "demo/demo-photos",
      repoFromParent: true,
      repoHost: null,
      sameRepoAs: ["demo-photos", "demo-gone"],
    });
    expect(sameRepoNames(parent, [projectView({ name: "demo-photos" })])).toEqual(["demo-photos"]);
    const twice = unregisteredDeploy({ sameRepoAs: ["demo-a", "demo-b"] });
    expect(
      sameRepoNames(twice, [projectView({ name: "demo-b" }), projectView({ name: "demo-a" })]),
    ).toEqual(["demo-a", "demo-b"]);

    const cases: [UnregisteredDeploy, string[], RepoCell][] = [
      [unregisteredDeploy(), [], { text: "github.com/demo/demo-shop", notes: [] }],
      [unregisteredDeploy({ repoHost: null }), [], { text: "demo/demo-shop", notes: [] }],
      [
        parent,
        ["demo-photos"],
        {
          text: "demo/demo-photos (위쪽 폴더의 저장소)",
          notes: ["같은 저장소로 등록한 프로젝트: demo-photos"],
        },
      ],
      [
        twice,
        ["demo-a", "demo-b"],
        {
          text: "github.com/demo/demo-shop",
          notes: ["같은 저장소로 등록한 프로젝트: demo-a, demo-b"],
        },
      ],
      [
        unregisteredDeploy({ repo: null, repoHost: null }),
        [],
        { text: "알 수 없음", notes: ["읽지 못했거나 개인 계정의 저장소가 아닙니다"] },
      ],
      [
        unregisteredDeploy({ repo: null, repoHost: null, unread: "unsafe" }),
        [],
        { text: "알 수 없음", notes: ["소유자가 다른 폴더라 git이 읽기를 거절했습니다"] },
      ],
      [
        unregisteredDeploy({ unread: "timeout", sameRepoAs: ["demo-photos"] }),
        ["demo-photos"],
        {
          text: "github.com/demo/demo-shop",
          notes: ["같은 저장소로 등록한 프로젝트: demo-photos", "시간 안에 폴더를 읽지 못했습니다"],
        },
      ],
    ];
    for (const [row, same, cell] of cases) {
      expect(repoCell(row, same)).toEqual(cell);
    }
  });
});
