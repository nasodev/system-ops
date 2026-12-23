// 떠 있는 것(서버 탭과 서비스 열)의 계산입니다. 화면은 그리기만 합니다.
// 낱말의 글은 이 파일의 표에서 Object.hasOwn으로 찾습니다. 받아 주는 낱말과 표에 없는 낱말은 "알 수 없음" 쪽 글이고 초록이 되지 않습니다.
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
  DeployedFolder,
  DeployedProject,
  DeviceSection,
  DeviceView,
  Finding,
  LinkedBy,
  ProjectSummary,
  ProjectView,
  Severity,
  UnreadReason,
  UnregisteredDeploy,
} from "../types";
import { sortFindings, timeAgo } from "./findings";
import { staleFetch } from "./projects";

// 받아 주는 낱말과 표에 없는 낱말의 글입니다.
export const UNKNOWN = "알 수 없음";

// 표에서 낱말의 글을 찾습니다. 표에 없는 낱말(constructor 같은 이름 포함)은 null입니다.
export function lookupText(table: Readonly<Record<string, string>>, word: string): string | null {
  return Object.hasOwn(table, word) ? table[word] : null;
}

// 떠 있는 것을 읽지 못한 까닭(첫 묶음 위의 글)입니다. Rust의 DeployState::sentence와 같은 글이어야 합니다.
export const DEPLOY_STATE_TEXT = {
  "no-docker": "그 서버에서 docker 명령을 찾지 못했습니다.",
  "no-path": "셸의 PATH를 읽지 못해 docker를 찾지 못했습니다.",
  "no-permission": "그 계정으로는 docker를 쓸 권한이 없습니다.",
  "no-daemon": "docker가 켜져 있지 않습니다.",
  failed: "docker 명령이 실패했습니다.",
  timeout: "시간 안에 다 읽지 못했습니다.",
  cut: "답이 중간에 끊겨 다 읽지 못했습니다.",
  "too-many": "컨테이너가 너무 많아 다 읽지 못했습니다.",
  unknown: "읽지 못한 까닭을 알 수 없습니다.",
} as const satisfies Record<Exclude<DeployState, "read">, string>;

// read는 ""(다 읽어 까닭이 없음), 표에 있는 낱말은 그 문장, 그 밖(표에 없는 낱말, constructor 같은 이름)은 unknown의 문장입니다.
export function deployStateSentence(state: DeployState): string {
  if (state === "read") return "";
  return lookupText(DEPLOY_STATE_TEXT, state) ?? DEPLOY_STATE_TEXT.unknown;
}

// 이름으로만 이은 줄의 이름 아래 덧글과, 이은 방법을 모르는 줄의 덧글입니다.
export const NAME_LINKED = "이름으로 이음";
export const LINK_UNKNOWN = "이은 방법을 알 수 없음";

// 이어진 줄의 이름에 다는 title입니다.
export const LINK_TITLE = {
  "source-label": "원격 주소로 이음 (이미지의 소스 라벨)",
  "image-name": "원격 주소로 이음 (이미지 이름)",
  "folder-remote": "원격 주소로 이음 (서버 폴더의 원격 주소)",
  "compose-name": "원격 주소로는 잇지 못해 이름이 같은 것을 이었습니다. 다른 것일 수 있습니다",
  "container-name": "원격 주소로는 잇지 못해 이름이 같은 것을 이었습니다. 다른 것일 수 있습니다",
} as const satisfies Record<Exclude<LinkedBy, "other">, string>;

export type LinkText = {
  // 이름의 title입니다. 이은 방법을 모르면 null입니다.
  title: string | null;
  // 이름 아래 덧글입니다. 원격 주소로 이었으면 null입니다.
  note: string | null;
};

// source-label·image-name·folder-remote는 { title, note: null }, compose-name·container-name은 note가 NAME_LINKED,
// other·표에 없는 낱말·null(컨테이너가 있는데 이은 방법이 없는 맞지 않는 값)은 { title: null, note: LINK_UNKNOWN }입니다.
export function linkText(linkedBy: LinkedBy | null): LinkText {
  const title = linkedBy === null ? null : lookupText(LINK_TITLE, linkedBy);
  if (title === null) return { title: null, note: LINK_UNKNOWN };
  const byName = linkedBy === "compose-name" || linkedBy === "container-name";
  return { title, note: byName ? NAME_LINKED : null };
}

// 반영된 커밋 칸의 근원 글입니다.
export const COMMIT_SOURCE_TEXT = {
  "image-label": "이미지 라벨",
  "image-tag": "이미지 꼬리표",
  "server-folder": "서버 폴더",
} as const satisfies Record<Exclude<CommitSource, "mixed" | "unknown">, string>;
export const MIXED_COMMITS = "컨테이너마다 다름";
// commit.partial이면 칸의 글 뒤에 " · "와 함께 붙입니다.
export const PARTIAL_NOTE = "일부 컨테이너에서만 읽음";
// 근원이 서버 폴더인 줄의 아래 줄과 그 title입니다.
export const RUNS_MAY_DIFFER = "도는 것과 다를 수 있음";
export const SERVER_FOLDER_TITLE =
  "서버의 저장소 폴더에 끌어온 커밋입니다. 컨테이너가 도는 것과 다를 수 있습니다";
// 근원이 unknown인 줄의 title입니다.
export const COMMIT_UNKNOWN_TITLE =
  "이미지에 커밋 라벨이나 커밋 꼴의 꼬리표가 없고, 같은 저장소로 확인된 서버 폴더도 없습니다";

export type CommitCell = {
  // 앞 7자(short)와 전체 값(full, code의 title)입니다. 커밋을 보이지 않는 갈래는 null입니다.
  code: { short: string; full: string } | null;
  // 근원 글, MIXED_COMMITS, UNKNOWN 가운데 하나입니다.
  label: string;
  // label의 title입니다. source가 꼭 "unknown"일 때만 COMMIT_UNKNOWN_TITLE입니다.
  title: string | null;
  // 참이면 칸의 글 뒤에 " · 일부 컨테이너에서만 읽음"을 붙입니다. 근원과 상관없이 commit.partial 그대로입니다.
  partial: boolean;
  // 근원이 server-folder이고 커밋을 보일 때만 { text: RUNS_MAY_DIFFER, title: SERVER_FOLDER_TITLE }입니다.
  below: { text: string; title: string } | null;
};

// 갈래의 차례: mixed → MIXED_COMMITS / 표의 셋이고 value가 있음 → 앞 7자와 근원 / 그 밖(unknown, 표에 없는 낱말, value가 null) → UNKNOWN.
export function commitCell(commit: DeployedCommit): CommitCell {
  const partial = commit.partial;
  if (commit.source === "mixed") {
    return { code: null, label: MIXED_COMMITS, title: null, partial, below: null };
  }
  const label = lookupText(COMMIT_SOURCE_TEXT, commit.source);
  if (label !== null && commit.value !== null) {
    return {
      code: { short: commit.value.slice(0, 7), full: commit.value },
      label,
      title: null,
      partial,
      below:
        commit.source === "server-folder"
          ? { text: RUNS_MAY_DIFFER, title: SERVER_FOLDER_TITLE }
          : null,
    };
  }
  return {
    code: null,
    label: UNKNOWN,
    title: commit.source === "unknown" ? COMMIT_UNKNOWN_TITLE : null,
    partial,
    below: null,
  };
}

// 다시 시작 수가 이 수에 닿으면 Rust 규칙이 결과를 냅니다. 화면은 초록 점에만 씁니다. Rust의 RESTART_ALERT와 같은 값이어야 합니다.
export const RESTART_ALERT = 5;

// 컨테이너 줄의 상태 글입니다. exited는 종료 코드로 세 갈래라 표에 없습니다.
export const CONTAINER_STATUS_TEXT = {
  running: "도는 중",
  restarting: "다시 시작을 되풀이함",
  dead: "죽은 상태",
  created: "만들어 둠",
  paused: "잠시 멈춤",
  removing: "지우는 중",
} as const satisfies Record<Exclude<ContainerStatus, "exited" | "other">, string>;

// 컨테이너 줄의 상태 확인 글입니다. unhealthy는 어느 상태든, 나머지는 running일 때만 붙습니다.
export const CONTAINER_HEALTH_TEXT = {
  starting: "상태 확인 중",
  healthy: "상태 확인 통과",
  unhealthy: "상태 확인 실패",
} as const satisfies Record<Exclude<ContainerHealth, "none" | "other">, string>;

// 종료 코드를 모르는 exited의 상태 글입니다.
const EXITED_CODE_UNKNOWN = "멈춤 (종료 코드 모름)";
// 다시 시작 수를 모를 때의 조각입니다.
const RESTARTS_UNKNOWN = "다시 시작 수 모름";
// source가 mixed인 줄에서 컨테이너의 커밋을 모를 때의 조각입니다.
const CONTAINER_COMMIT_UNKNOWN = "커밋 모름";

// 상태 조각입니다. exited는 종료 코드로 세 갈래입니다.
function statusPart(container: DeployedContainer): string {
  if (container.status === "exited") {
    const code = container.exitCode;
    if (code === null) return EXITED_CODE_UNKNOWN;
    return code === 0 ? "멈춤 (종료 코드 0)" : `오류로 멈춤 (종료 코드 ${code})`;
  }
  return lookupText(CONTAINER_STATUS_TEXT, container.status) ?? `상태: ${UNKNOWN}`;
}

// 상태 확인 조각입니다. 없으면 null입니다.
function healthPart(container: DeployedContainer): string | null {
  if (container.health === "none") return null;
  if (container.health === "unhealthy") return CONTAINER_HEALTH_TEXT.unhealthy;
  if (container.status !== "running") return null;
  return lookupText(CONTAINER_HEALTH_TEXT, container.health) ?? `상태 확인: ${UNKNOWN}`;
}

// 다시 시작 조각입니다. 0번이면 null입니다.
function restartsPart(container: DeployedContainer): string | null {
  if (container.restarts === null) return RESTARTS_UNKNOWN;
  return container.restarts > 0 ? `다시 시작 ${container.restarts}번` : null;
}

// 상태, 상태 확인, 다시 시작, 커밋(source가 mixed일 때만)의 차례로 " · "를 넣어 잇습니다.
export function containerText(container: DeployedContainer, source: CommitSource): string {
  const parts = [statusPart(container), healthPart(container), restartsPart(container)];
  if (source === "mixed") {
    parts.push(container.commit === null ? CONTAINER_COMMIT_UNKNOWN : container.commit.slice(0, 7));
  }
  return parts.filter((part): part is string => part !== null).join(" · ");
}

// 컨테이너 이름의 title: "이미지 … · 서비스 …". 없는 것은 빼고 둘 다 없으면 null입니다.
export function containerTitle(container: DeployedContainer): string | null {
  const parts: string[] = [];
  if (container.image !== null) parts.push(`이미지 ${container.image}`);
  if (container.service !== null) parts.push(`서비스 ${container.service}`);
  return parts.length === 0 ? null : parts.join(" · ");
}

// 결과가 없을 때 초록 점인지입니다. status가 running, health가 healthy나 none, restarts가 수이고 RESTART_ALERT보다 작을 때뿐입니다.
export function isGreenContainer(container: DeployedContainer): boolean {
  return (
    container.status === "running" &&
    (container.health === "healthy" || container.health === "none") &&
    container.restarts !== null &&
    container.restarts < RESTART_ALERT
  );
}

// 점의 색 낱말입니다. 화면의 색 표가 이 낱말을 열쇠로 씁니다.
export type DotTone = Severity | "ok" | "neutral";

// 그 컨테이너의 결과가 있으면 그 등급, 없고 isGreenContainer면 "ok", 그 밖은 "neutral"입니다.
export function dotTone(container: DeployedContainer, finding: Finding | undefined): DotTone {
  if (finding !== undefined) return finding.severity;
  return isGreenContainer(container) ? "ok" : "neutral";
}

// 견주지 못한 끝(not-comparable)의 앞 낱말과 괄호 안 까닭입니다. Rust의 compare_text와 같은 글이어야 합니다.
export const NOT_COMPARABLE = "견줄 수 없음";
export const NOT_COMPARABLE_REASON_TEXT = {
  "no-folder": "system-ops를 켠 장비에 폴더 없음",
  "no-base": "기준 가지 없음",
  "not-read": "이번 점검에서 프로젝트를 읽지 못함",
  ambiguous: "짧은 커밋이 여럿에 맞음",
  shallow: "system-ops를 켠 장비의 저장소가 얕은 복제",
} as const satisfies Partial<Record<CompareReason, string>>;

// 반영된 커밋을 견주지 못한 끝(unknown)의 괄호 안 까닭입니다. 앞 낱말은 UNKNOWN입니다.
export const UNKNOWN_REASON_TEXT = {
  "no-commit": "반영된 커밋을 알 수 없음",
  "mixed-commits": "컨테이너마다 커밋이 다름",
  "git-failed": "system-ops를 켠 장비의 git이 답하지 못함",
  "folder-unread": "서버 폴더를 읽지 못함",
} as const satisfies Partial<Record<CompareReason, string>>;

// 견줌 칸 아래 줄입니다. missing-commit은 result로, no-folder와 no-base는 result가 not-comparable일 때만 reason으로 찾습니다.
export const COMPARE_BELOW = {
  "missing-commit": "받아 온 뒤 다시 점검하세요",
  // [Q2] 폴더를 적으라는 아래 줄은 Q2의 답에 따라 글이 바뀔 수 있는 자리입니다.
  "no-folder": "등록 화면의 프로젝트 수정에서 폴더를 적으면 견줍니다",
  "no-base": "프로젝트에 기준 가지를 적으면 견줍니다",
} as const;

// 수가 없을 때의 앞 낱말입니다. 수가 있으면 behind와 ahead는 "N커밋 뒤"와 "N커밋 앞"입니다.
const COMPARE_HEAD = {
  same: "같음",
  behind: "뒤처짐",
  ahead: "앞섬",
  diverged: "갈라짐",
  "missing-commit": "system-ops를 켠 장비에 없는 커밋",
} as const satisfies Partial<Record<CompareResult, string>>;

export type CompareCell = {
  // 앞 낱말입니다. 배지와 서비스 칸이 이 글만 따로 씁니다.
  head: string;
  // 앞 낱말 뒤의 글입니다. " (main a1b2c3d)" 꼴이거나 ""(앞의 빈칸까지 없음)입니다.
  rest: string;
  // 칸 아래 줄입니다. 없으면 null입니다.
  below: string | null;
  // result가 behind·ahead·diverged입니다. 그 프로젝트의 deploy.mismatch 결과가 있으면 head를 배지로 그립니다.
  mismatchable: boolean;
  // result가 same입니다. 초록인지는 isGreenSame이 봅니다.
  same: boolean;
};

// 괄호 글입니다. 조각이 없으면 ""입니다.
function parenText(parts: readonly string[]): string {
  return parts.length === 0 ? "" : ` (${parts.join(" ")})`;
}

// head + rest가 Rust compare_text의 글과 같습니다. missing-commit만 Rust는 `${head}${rest}. ${below}`입니다.
// 견준 끝의 괄호는 base와 baseCommit 가운데 있는 것만 빈칸으로 잇고, diverged는 두 수가 다 있으면 " · 앞 {ahead}, 뒤 {behind}"를 괄호 안에 더합니다(괄호가 비면 "(앞 2, 뒤 3)").
// 견주지 못한 끝은 기준 가지를 적지 않고, 그 끝의 표에 있는 까닭만 괄호에 적습니다. 표에 없는 result는 { head: UNKNOWN, rest: "", below: null }입니다.
export function compareCell(compare: DeployCompare): CompareCell {
  const { result, reason } = compare;
  if (result === "not-comparable" || result === "unknown") {
    const isNot = result === "not-comparable";
    const table: Readonly<Record<string, string>> = isNot
      ? NOT_COMPARABLE_REASON_TEXT
      : UNKNOWN_REASON_TEXT;
    const because = reason !== null ? lookupText(table, reason) : null;
    const below =
      isNot && (reason === "no-folder" || reason === "no-base") ? COMPARE_BELOW[reason] : null;
    return {
      head: isNot ? NOT_COMPARABLE : UNKNOWN,
      rest: because === null ? "" : ` (${because})`,
      below,
      mismatchable: false,
      same: false,
    };
  }
  if (lookupText(COMPARE_HEAD, result) === null) {
    return { head: UNKNOWN, rest: "", below: null, mismatchable: false, same: false };
  }
  const known = result as keyof typeof COMPARE_HEAD;
  const bases = [compare.base, compare.baseCommit].filter((part): part is string => part !== null);
  let head: string = COMPARE_HEAD[known];
  let rest = parenText(bases);
  if (known === "behind" && compare.behind !== null) head = `${compare.behind}커밋 뒤`;
  if (known === "ahead" && compare.ahead !== null) head = `${compare.ahead}커밋 앞`;
  if (known === "diverged" && compare.ahead !== null && compare.behind !== null) {
    const counts = `앞 ${compare.ahead}, 뒤 ${compare.behind}`;
    rest = bases.length === 0 ? ` (${counts})` : ` (${bases.join(" ")} · ${counts})`;
  }
  return {
    head,
    rest,
    below: known === "missing-commit" ? COMPARE_BELOW["missing-commit"] : null,
    mismatchable: known === "behind" || known === "ahead" || known === "diverged",
    same: known === "same",
  };
}

// 견준 뒤 기준 가지가 움직였을 때의 아래 줄입니다.
export const BASE_CHANGED = "그 뒤로 기준 가지가 바뀌었습니다. 점검하면 다시 견줍니다";

export type BaseNote = {
  // 괄호 뒤에 " · "와 함께 붙이는 받아 둔 때의 글(staleFetch의 글 그대로)입니다. 없으면 null입니다.
  stale: string | null;
  // 참이면 칸 아래에 BASE_CHANGED를 적습니다.
  changed: boolean;
};

// result가 same·behind·ahead·diverged·missing-commit이고, project?.git이 있고, git.head와 compare.baseCommit이 둘 다 있을 때만 봅니다.
// 두 글이 같으면 git.from이 remoteBase일 때 stale에 staleFetch(git.fetchedAt, now)를, 다르면 changed를 참으로 둡니다. 그 밖은 { stale: null, changed: false }입니다.
export function baseNote(
  compare: DeployCompare,
  project: ProjectSummary | undefined,
  now: Date,
): BaseNote {
  const none: BaseNote = { stale: null, changed: false };
  if (lookupText(COMPARE_HEAD, compare.result) === null) return none;
  const git = project?.git ?? null;
  if (git === null || git.head === null || compare.baseCommit === null) return none;
  if (git.head !== compare.baseCommit) return { stale: null, changed: true };
  return {
    stale: git.from === "remoteBase" ? staleFetch(git.fetchedAt, now) : null,
    changed: false,
  };
}

// 떠 있는 것의 지난 값을 구역(장비)과 따로 판정합니다.
// fresh는 새 표, missed는 이번에 읽지 못함(지난 표가 있으면 흐림), kept는 장비째 지난 값, not-asked는 칸이 없는 옛 보고서입니다.
export type DeployLook =
  | { kind: "not-asked" }
  | { kind: "fresh"; deploy: DeploySection; readAt: string }
  | { kind: "missed"; deploy: DeploySection; reason: string; last: string | null }
  | { kind: "kept"; deploy: DeploySection | null; last: string | null };

// 차례: 구역의 state가 read가 아니면 kept(last는 deploy?.readAt ?? null) → deploy가 없으면 not-asked
// → deploy.state가 read이고 readAt이 있으면 fresh → 그 밖은 missed(last는 deploy.readAt).
// missed의 reason은 deploy.state가 read(readAt이 없는 맞지 않는 값)이면 DEPLOY_STATE_TEXT.unknown, 아니면 deployStateSentence(deploy.state)입니다.
export function deployLook(section: DeviceSection): DeployLook {
  const deploy = section.deploy;
  if (section.state !== "read") {
    return { kind: "kept", deploy: deploy ?? null, last: deploy?.readAt ?? null };
  }
  if (deploy === undefined) return { kind: "not-asked" };
  if (deploy.state === "read" && deploy.readAt !== null) {
    return { kind: "fresh", deploy, readAt: deploy.readAt };
  }
  const reason =
    deploy.state === "read" ? DEPLOY_STATE_TEXT.unknown : deployStateSentence(deploy.state);
  return { kind: "missed", deploy, reason, last: deploy.readAt };
}

// 흐린 표의 "N일 전에 읽은 결과"에 쓰는 때입니다. missed와 kept의 last, 그 밖은 null입니다.
export function lastReadAtOf(look: DeployLook): string | null {
  return look.kind === "missed" || look.kind === "kept" ? look.last : null;
}

// 첫 묶음의 표와 둘째 묶음이 함께 쓰는 칸입니다. 둘째 묶음은 첫 묶음의 표가 있을 때만 그립니다.
// fresh는 새 표와 읽은 때, missed·kept는 칸과 지난 때가 다 있을 때 지난 표(fresh 거짓)이고, 그 밖(not-asked, 다 읽은 적이 없음)은 null입니다.
export function deployTableOf(
  look: DeployLook,
): { deploy: DeploySection; readAt: string; fresh: boolean } | null {
  switch (look.kind) {
    case "fresh":
      return { deploy: look.deploy, readAt: look.readAt, fresh: true };
    case "missed":
    case "kept":
      return look.deploy !== null && look.last !== null
        ? { deploy: look.deploy, readAt: look.last, fresh: false }
        : null;
    case "not-asked":
      return null;
  }
}

// 이어진 줄인지입니다. 이은 방법이 없어도 컨테이너가 있으면 이어진 줄로 봅니다(맞지 않는 값).
export function isLinkedRow(project: DeployedProject): boolean {
  return project.linkedBy !== null || project.containers.length > 0;
}

export type DeployRow =
  | { kind: "linked"; project: DeployedProject; stale: boolean }
  | { kind: "missing"; project: DeployedProject }
  | { kind: "pending"; name: string }
  | { kind: "blocked"; name: string };

// 보고서의 줄(이어진 줄과 못 찾은 줄)을 보고서 차례대로 두고, 그 뒤에 설정에서 deployed가 server이고 보고서에 없는 것을 설정 차례대로 둡니다.
// 설정의 줄은 blocked가 있으면 blocked, 없으면 pending입니다. linked의 stale은 isStaleRow입니다.
export function deployRows(
  deploy: DeploySection,
  projects: readonly ProjectView[],
  server: string,
): DeployRow[] {
  const rows: DeployRow[] = deploy.projects.map((project) =>
    isLinkedRow(project)
      ? { kind: "linked", project, stale: isStaleRow(deploy, project) }
      : { kind: "missing", project },
  );
  const reported = new Set(deploy.projects.map((project) => project.name));
  for (const project of projects) {
    if (project.deployed !== server || reported.has(project.name)) continue;
    rows.push(
      project.blocked !== undefined
        ? { kind: "blocked", name: project.name }
        : { kind: "pending", name: project.name },
    );
  }
  return rows;
}

// 이어진 줄이고, lastSeenAt과 deploy.readAt 가운데 null이 있거나 !(new Date(lastSeenAt).getTime() >= new Date(readAt).getTime())면 지난 줄입니다.
// 때로 읽히지 않는 값은 NaN이라 견줌이 거짓이 되어 지난 줄입니다.
export function isStaleRow(deploy: DeploySection, project: DeployedProject): boolean {
  if (!isLinkedRow(project)) return false;
  const seen = project.lastSeenAt;
  const read = deploy.readAt;
  if (seen === null || read === null) return true;
  return !(new Date(seen).getTime() >= new Date(read).getTime());
}

// 다 읽지 못한 답에서 줄을 찾지 못했을 때의 첫 문장입니다(마침표 없이 둡니다. 괄호의 때가 그 앞에 들어갑니다).
const MAYBE_MISSED = "서버의 답을 다 읽지 못해 찾지 못했을 수 있습니다";
// 다 읽은 답에서 줄을 찾지 못했을 때의 첫 문장입니다(MAYBE_MISSED와 같이 마침표 없이 둡니다).
const NOT_FOUND_HERE = "이 서버에서 찾지 못했습니다";
// 원격 주소가 없는 프로젝트의 못 찾은 줄 문장 맨 앞에 붙입니다. 뒤의 빈칸까지 이 글입니다.
const NO_REMOTE_FRONT = "원격 주소가 없어 이름으로만 찾습니다. ";

// 지난 줄의 이름 아래 글입니다: "서버의 답을 다 읽지 못해 찾지 못했을 수 있습니다 (마지막으로 본 때: 2일 전)".
// 때가 null이면 timeAgo 대신 UNKNOWN을 적습니다(읽을 수 없는 때는 timeAgo가 같은 글을 냅니다).
export function staleRowNote(project: DeployedProject, now: Date): string {
  const seen = project.lastSeenAt === null ? UNKNOWN : timeAgo(project.lastSeenAt, now);
  return `${MAYBE_MISSED} (마지막으로 본 때: ${seen})`;
}

// 서버 폴더 덧글입니다: "서버 폴더 ~/dev/demo-blog (main)". 가지를 모르면 괄호 없이 적습니다.
export function folderText(folder: DeployedFolder): string {
  return folder.branch === null
    ? `서버 폴더 ${folder.path}`
    : `서버 폴더 ${folder.path} (${folder.branch})`;
}

// 못 찾은 줄의 합친 칸 문장입니다.
// 첫 문장은 deploy.unsorted가 0이면 "이 서버에서 찾지 못했습니다", 아니면 "서버의 답을 다 읽지 못해 찾지 못했을 수 있습니다"이고,
// lastSeenAt이 때로 읽히면 마침표 앞에 " (마지막으로 본 때: N일 전)"을 넣습니다. null이거나 읽히지 않으면 괄호째 뺍니다.
// noRemote면 맨 앞에 "원격 주소가 없어 이름으로만 찾습니다. "를 붙입니다.
// [Q1] 끝의 '. 아래 "등록하지 않은 것"에 있는지 보세요.'는 등록하지 않은 것 묶음을 가리킵니다.
export function missingSentence(
  project: DeployedProject,
  deploy: DeploySection,
  noRemote: boolean,
  now: Date,
): string {
  const first = deploy.unsorted === 0 ? NOT_FOUND_HERE : MAYBE_MISSED;
  const seenAt = project.lastSeenAt;
  const seen =
    seenAt === null || Number.isNaN(new Date(seenAt).getTime())
      ? ""
      : ` (마지막으로 본 때: ${timeAgo(seenAt, now)})`;
  const front = noRemote ? NO_REMOTE_FRONT : "";
  return `${front}${first}${seen}. 아래 "등록하지 않은 것"에 있는지 보세요.`;
}

// 설정에만 있는 줄과 줄이 없을 때, 컨테이너가 하나도 없을 때의 글입니다.
export const PENDING_TEXT = "아직 읽지 않았습니다. 점검하면 보입니다.";
export const BLOCKED_TEXT = "막힌 프로젝트라 읽지 않습니다. 까닭은 등록 화면에 있습니다.";
export const NO_ROWS_NOTE =
  "이 서버에 떠 있다고 적은 프로젝트가 없습니다. 등록 화면의 프로젝트 수정에서 떠 있는 곳을 이 서버로 적으세요.";
export const NO_CONTAINERS_LINE = "이 서버에 떠 있는 컨테이너가 없습니다.";

// 표 바로 위의 가르지 못한 묶음이 있다는 줄입니다. count는 deploy.unsorted입니다.
export function unsortedLine(count: number): string {
  return `어느 프로젝트의 것인지 가르지 못한 묶음이 ${count}개 있습니다. 아래 줄의 답이 그 프로젝트의 전부가 아닐 수 있습니다.`;
}

// 다섯이 모두 맞을 때 참입니다: pending 줄이 없음, 이어진 줄과 못 찾은 줄의 containers가 모두 빔,
// deploy.unregistered가 빔, withheld가 0, unsorted가 0. 표가 새 값인지는 화면이 따로 봅니다(fresh && noContainersAnywhere).
// [Q1] unregistered는 화면이 가리기 전의 보고서 목록을 봅니다.
export function noContainersAnywhere(deploy: DeploySection, rows: readonly DeployRow[]): boolean {
  const rowsEmpty = rows.every((row) => {
    if (row.kind === "pending") return false;
    if (row.kind === "blocked") return true;
    return row.project.containers.length === 0;
  });
  return (
    rowsEmpty && deploy.unregistered.length === 0 && deploy.withheld === 0 && deploy.unsorted === 0
  );
}

// 견줌의 같음을 초록으로 그릴지입니다. 여덟이 모두 맞을 때만 참입니다:
// result가 same, commit.source가 image-label이나 image-tag, commit.partial이 거짓, deploy.unsorted가 0,
// 지난 줄이 아님(isStaleRow), linkedBy가 null이 아님, commit.value가 null이 아님,
// containers가 비지 않음(비면 컨테이너 칸이 알 수 없음이라 초록이 되지 않습니다).
export function isGreenSame(project: DeployedProject, deploy: DeploySection): boolean {
  const { commit } = project;
  return (
    project.compare.result === "same" &&
    (commit.source === "image-label" || commit.source === "image-tag") &&
    commit.partial === false &&
    deploy.unsorted === 0 &&
    !isStaleRow(deploy, project) &&
    project.linkedBy !== null &&
    commit.value !== null &&
    project.containers.length > 0
  );
}

// Rust가 지난 결과의 증거에 붙이는 표시 글입니다. Rust의 CARRIED_NOTE와 같은 글이어야 합니다.
export const CARRIED_NOTE = "이번 점검에서 확인하지 못해 지난 결과를 그대로 둡니다";
// 지난 결과를 그리는 배지와 결과 줄 글의 끝에 붙입니다.
export const CARRIED_SUFFIX = " (지난 결과)";

// 증거의 어느 줄이든 CARRIED_NOTE와 글자 그대로 같으면 지난 결과입니다(Rust is_carried와 같음).
export function isCarried(finding: Finding): boolean {
  return finding.evidence.some((line) => line === CARRIED_NOTE);
}

// 지난 결과면 text 끝에 CARRIED_SUFFIX를 붙이고, 아니면 text 그대로입니다.
export function withCarried(text: string, finding: Finding): string {
  return isCarried(finding) ? `${text}${CARRIED_SUFFIX}` : text;
}

// 견줄 수 없게 된 줄에 남은 mismatch 결과의 배지 글입니다.
export const STALE_MISMATCH_LABEL = "지난 결과";
// 못 찾은 줄 맨 앞의 배지 글입니다. 서비스 칸도 같은 글을 씁니다.
export const NOT_FOUND = "찾지 못함";
// 어느 줄에도 붙지 못한 deploy.* 결과의 작은 제목입니다.
export const UNMATCHED_TITLE = "줄을 찾지 못한 결과";

// 떠 있는 것 결과의 id입니다: "deploy.<kind>:<server>/<project>", 컨테이너는 "/<container>"가 더 붙습니다.
export function mismatchId(server: string, project: string): string {
  return `deploy.mismatch:${server}/${project}`;
}
export function goneId(server: string, project: string): string {
  return `deploy.gone:${server}/${project}`;
}
export function repoTokenId(server: string, project: string): string {
  return `deploy.repo-token:${server}/${project}`;
}
export function containerId(server: string, project: string, container: string): string {
  return `deploy.container:${server}/${project}/${container}`;
}

// 한 줄에 붙은 결과입니다. containers의 열쇠는 컨테이너 이름입니다.
export type RowFindings = {
  mismatch: Finding | null;
  gone: Finding | null;
  containers: Map<string, Finding>;
  underName: Finding[];
};

// rows의 열쇠는 프로젝트 이름입니다(이어진 줄과 못 찾은 줄만). unmatched는 표 아래 "줄을 찾지 못한 결과"입니다.
export type PlacedFindings = { rows: Map<string, RowFindings>; unmatched: Finding[] };

// 떠 있는 것 결과의 id 머리입니다.
const DEPLOY_PREFIX = "deploy.";

// 결과를 이름이 글자 그대로 같은 줄에만 붙입니다. 규칙은 이 함수 위 주석에 적은 차례 그대로입니다.
// 1. id가 deploy.로 시작하고 host === server인 결과만 봅니다. 나머지는 버리고 unmatched에도 넣지 않습니다.
// 2. kind는 id의 deploy. 뒤부터 첫 ":" 앞, tail은 첫 ":" 뒤의 글입니다. ":"가 없으면 붙일 줄이 없어 unmatched입니다.
// 3. 이어진 줄과 못 찾은 줄마다 빈 RowFindings로 시작합니다. 열쇠는 줄의 project.name이고 pending·blocked 줄에는 붙이지 않습니다.
// 4. 결과마다 자리를 정합니다. "줄"은 tail이 `${server}/${name}`(컨테이너는 `${server}/${name}/${c}`이고 c에 "/"가 없음)와 글자 그대로 같은 3번의 줄입니다.
//    - mismatch: 이어진 줄이면 mismatch. 못 찾은 줄이거나 줄이 없으면 unmatched.
//    - container: 이어진 줄에 이름이 c인 컨테이너가 있으면 containers(c → 결과). 줄은 있는데 그 컨테이너가 없으면 underName. 줄이 없으면 unmatched.
//    - gone: 못 찾은 줄이면 gone, 이어진 줄이면 underName, 줄이 없으면 unmatched.
//    - repo-token과 그 밖의 kind: tail이 `${server}/${name}`인 줄이 있으면 underName. 그 밖(컨테이너 꼴의 tail 포함)은 unmatched.
// 5. 각 underName과 unmatched는 sortFindings의 차례로 둡니다.
// 같은 자리(mismatch, gone, 같은 컨테이너)에 둘째 결과가 오면 underName에 둡니다. 숫자에 센 것이 빠지지 않게 하려는 것입니다.
export function placeFindings(
  findings: readonly Finding[],
  server: string,
  rows: readonly DeployRow[],
): PlacedFindings {
  const placed = new Map<string, RowFindings>();
  const linked = new Map<string, DeployedProject | null>();
  for (const row of rows) {
    if (row.kind !== "linked" && row.kind !== "missing") continue;
    const name = row.project.name;
    if (placed.has(name)) continue;
    placed.set(name, { mismatch: null, gone: null, containers: new Map(), underName: [] });
    linked.set(name, row.kind === "linked" ? row.project : null);
  }
  const unmatched: Finding[] = [];
  const head = `${server}/`;
  for (const finding of findings) {
    if (!finding.id.startsWith(DEPLOY_PREFIX) || finding.host !== server) continue;
    const colon = finding.id.indexOf(":");
    if (colon < 0) {
      unmatched.push(finding);
      continue;
    }
    const kind = finding.id.slice(DEPLOY_PREFIX.length, colon);
    const tail = finding.id.slice(colon + 1);
    const path = tail.startsWith(head) ? tail.slice(head.length) : null;
    if (kind === "container") {
      const slash = path === null ? -1 : path.lastIndexOf("/");
      const name = path === null || slash < 0 ? null : path.slice(0, slash);
      const spot = name === null ? undefined : placed.get(name);
      if (path === null || name === null || spot === undefined) {
        unmatched.push(finding);
        continue;
      }
      const container = path.slice(slash + 1);
      const project = linked.get(name) ?? null;
      const known = project?.containers.some((c) => c.name === container) ?? false;
      if (known && !spot.containers.has(container)) spot.containers.set(container, finding);
      else spot.underName.push(finding);
      continue;
    }
    const spot = path === null ? undefined : placed.get(path);
    if (path === null || spot === undefined) {
      unmatched.push(finding);
      continue;
    }
    const isLinked = linked.get(path) !== null;
    if (kind === "mismatch") {
      if (isLinked && spot.mismatch === null) spot.mismatch = finding;
      else if (isLinked) spot.underName.push(finding);
      else unmatched.push(finding);
    } else if (kind === "gone" && !isLinked && spot.gone === null) {
      spot.gone = finding;
    } else {
      spot.underName.push(finding);
    }
  }
  for (const spot of placed.values()) spot.underName = sortFindings(spot.underName);
  return { rows: placed, unmatched: sortFindings(unmatched) };
}

// 그 서버에서 이을 프로젝트가 있는지입니다. 떠 있는 곳이 그 서버이고, 구분이 서버와 같고, 막히지 않은 프로젝트입니다.
// tabMark의 조용한 예외가 씁니다. blocked는 값이 없으면 키째 없습니다.
export function hasLinkableProjects(projects: readonly ProjectView[], device: DeviceView): boolean {
  return projects.some(
    (p) => p.deployed === device.name && p.scope === device.scope && p.blocked === undefined,
  );
}

// 읽지 못한 까닭의 글입니다. 칸 아래의 작은 글이라 마침표가 없습니다.
export const UNREAD_REASON_TEXT = {
  "no-git": "이 서버에서 git 명령을 찾지 못해 폴더를 읽지 못했습니다",
  unsafe: "소유자가 다른 폴더라 git이 읽기를 거절했습니다",
  failed: "폴더를 읽는 git 명령이 실패했습니다",
  timeout: "시간 안에 폴더를 읽지 못했습니다",
  dropped: "잇는 데 쓰는 값 일부를 읽지 못했습니다",
} as const satisfies Record<Exclude<UnreadReason, "other">, string>;

const UNREAD_UNKNOWN = "읽지 못한 까닭을 알 수 없습니다";

// 읽지 못한 까닭의 글을 찾습니다. other와 표에 없는 낱말은 알 수 없다는 글입니다.
export function unreadReasonText(reason: UnreadReason): string {
  return lookupText(UNREAD_REASON_TEXT, reason) ?? UNREAD_UNKNOWN;
}

// [Q1] git 원격 주소를 "주인/이름"(소문자)으로 줄입니다. Rust의 parse_remote와 같은 규칙입니다.
export function repoOf(remote: string): string | null {
  const url = remote.trim();
  let path: string;
  const schemeAt = url.indexOf("://");
  if (schemeAt !== -1) {
    if (url.slice(0, schemeAt).toLowerCase() === "file") return null;
    const rest = url.slice(schemeAt + 3);
    const slash = rest.indexOf("/");
    if (slash === -1) return null;
    path = rest.slice(slash + 1);
  } else {
    const colon = url.indexOf(":");
    if (colon === -1) return null;
    const host = url.slice(0, colon);
    if (host === "" || host.includes("/")) return null;
    path = url.slice(colon + 1);
  }
  path = path.replace(/^\/+|\/+$/g, "");
  if (path.endsWith(".git")) path = path.slice(0, -".git".length);
  path = path.replace(/\/+$/, "");
  const slash = path.indexOf("/");
  if (slash === -1) return null;
  const owner = path.slice(0, slash);
  const name = path.slice(slash + 1).replace(/^\/+/, "");
  if (owner === "" || name === "") return null;
  return `${owner.toLowerCase()}/${name.toLowerCase()}`;
}

// [Q1] 이 서버에 떠 있다고 적은 프로젝트와 같은 저장소의 후보인지입니다. 읽지 못하면 가리지 않습니다.
export function hiddenByRegistration(
  row: UnregisteredDeploy,
  projects: readonly ProjectView[],
  server: string,
): boolean {
  if (row.repo === null) return false;
  const repo = row.repo.toLowerCase();
  return projects.some(
    (p) => p.deployed === server && p.remote !== undefined && repoOf(p.remote) === repo,
  );
}

// [Q1] 가리고 남은 등록하지 않은 것입니다. 보고서 차례 그대로입니다.
export function visibleUnregistered(
  deploy: DeploySection,
  projects: readonly ProjectView[],
  server: string,
): UnregisteredDeploy[] {
  return deploy.unregistered.filter((row) => !hiddenByRegistration(row, projects, server));
}

// [Q1] 같은 저장소로 등록한 프로젝트 가운데 설정에 지금 있는 이름만, sameRepoAs의 차례로 돌려줍니다.
export function sameRepoNames(row: UnregisteredDeploy, projects: readonly ProjectView[]): string[] {
  return row.sameRepoAs.filter((name) => projects.some((p) => p.name === name));
}

// [Q1] 저장소 칸의 윗줄(text)과 아래 줄(notes)입니다.
export type RepoCell = { text: string; notes: string[] };

// [Q1] 위쪽 폴더에서 읽은 저장소의 윗줄 끝에 붙입니다. 앞의 빈칸까지 이 글입니다.
const FROM_PARENT_SUFFIX = " (위쪽 폴더의 저장소)";
// [Q1] 저장소를 모르고 읽지 못한 까닭도 없을 때의 아래 줄입니다.
const REPO_UNKNOWN_NOTE = "읽지 못했거나 개인 계정의 저장소가 아닙니다";

// [Q1] 저장소 칸의 글입니다. 아래 줄은 같은 저장소의 이름, 읽지 못한 까닭, 저장소를 모르는 말 차례입니다.
export function repoCell(row: UnregisteredDeploy, same: readonly string[]): RepoCell {
  let text = UNKNOWN;
  if (row.repo !== null) {
    text = `${row.repoHost !== null ? `${row.repoHost}/` : ""}${row.repo}`;
    if (row.repoFromParent) text += FROM_PARENT_SUFFIX;
  }
  const notes: string[] = [];
  if (same.length > 0) notes.push(`같은 저장소로 등록한 프로젝트: ${same.join(", ")}`);
  if (row.unread !== null) notes.push(unreadReasonText(row.unread));
  else if (row.repo === null) notes.push(REPO_UNKNOWN_NOTE);
  return { text, notes };
}
