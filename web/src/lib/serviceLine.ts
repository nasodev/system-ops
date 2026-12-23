// 프로젝트 화면 서비스 칸의 둘째 줄을 개인 보고서에서 셉니다. 화면은 그리기만 합니다.
// 판정(지난 값, 이어진 줄, 지난 줄, 초록 점)은 서버 탭과 같은 lib/deploy.ts의 함수를 부릅니다.
// lib/deploy.ts와 lib/programs.ts가 서로 가져오지 않도록 이 칸의 요약은 따로 둡니다.
import type { DeployedContainer, Finding, Report, Severity } from "../types";
import {
  compareCell,
  containerId,
  deployLook,
  type DotTone,
  goneId,
  isGreenContainer,
  isLinkedRow,
  isStaleRow,
  lastReadAtOf,
  lookupText,
  mismatchId,
  NOT_FOUND,
  staleRowNote,
} from "./deploy";
import { highestSeverity } from "./findings";
import { REACH_LABEL, timeAgoAt } from "./programs";

// 그 서버의 구역이나 그 프로젝트의 줄이 없을 때의 글입니다.
export const NOT_READ_YET = "아직 읽지 않음";
// 못 찾은 줄인데 가르지 못한 묶음이 있을 때의 글이고, 지난 줄의 끝에도 " · " 뒤에 붙습니다.
export const MAYBE_NOT_FOUND = "찾지 못했을 수 있음";

// 서비스 칸의 둘째 줄입니다. 화면은 이 값을 글과 class로 옮기기만 합니다.
export type ServiceLine = {
  // 앞 글입니다: 아직 읽지 않음, 닿지 못함, 읽지 못함, 찾지 못함, 찾지 못했을 수 있음, 또는 견준 끝.
  head: string;
  // 앞 글의 색입니다. 못 찾은 줄은 deploy.gone, 이어진 줄은 deploy.mismatch 결과의 등급이고 없으면 null입니다. 초록은 오지 않습니다.
  headTone: Severity | null;
  // 이어진 줄에만 있습니다. 점의 색, 컨테이너 수의 글, 결과가 있는 컨테이너가 있는지입니다.
  containers: { dot: DotTone; text: string; flagged: boolean } | null;
  // 지난 줄이면 참입니다. 화면이 끝에 " · 찾지 못했을 수 있음"을 붙입니다.
  staleRow: boolean;
  // 그 서버의 표가 지난 값이거나 지난 줄이면 참입니다. 화면이 DIMMED를 줍니다.
  dimmed: boolean;
  // 줄 전체의 title입니다. 지난 줄의 글, 지난 값의 글, 읽지 못한 까닭 가운데 앞의 것이고 없으면 null입니다.
  title: string | null;
  // 색 글과 결과가 있는 컨테이너 조각에 다는 title입니다.
  findingTitle: string;
};

// 컨테이너 조각의 글입니다. 컨테이너가 하나도 없으면 빈 목록이 초록으로 읽히지 않게 수를 모른다고 적습니다.
function containersText(total: number, flagged: number): string {
  if (total === 0) return "컨테이너 알 수 없음";
  if (flagged === 0) return `컨테이너 ${total}개`;
  return `컨테이너 ${total}개 가운데 ${flagged}개 문제`;
}

// 이어진 줄의 컨테이너 조각입니다. 결과는 id가 그 컨테이너의 이름과 글자 그대로 같은 것만 봅니다.
function containersOf(
  containers: readonly DeployedContainer[],
  findings: readonly Finding[],
  server: string,
  project: string,
): { dot: DotTone; text: string; flagged: boolean } {
  const flagged: Finding[] = [];
  for (const container of containers) {
    const id = containerId(server, project, container.name);
    const found = findings.find((f) => f.id === id);
    if (found !== undefined) flagged.push(found);
  }
  const highest = highestSeverity(flagged);
  const dot: DotTone =
    highest !== null
      ? highest
      : containers.length > 0 && containers.every(isGreenContainer)
        ? "ok"
        : "neutral";
  return {
    dot,
    text: containersText(containers.length, flagged.length),
    flagged: flagged.length > 0,
  };
}

// 결과 가운데 id가 글자 그대로 같은 것의 등급입니다. 없으면 null입니다.
function toneOf(findings: readonly Finding[], id: string): Severity | null {
  return findings.find((f) => f.id === id)?.severity ?? null;
}

// personal: 개인 보고서(없으면 null). server: 그 프로젝트가 떠 있다고 적은 서버 이름(CONTAINER가 아님).
// project: 프로젝트 이름. now: 때를 셀 지금 시각.
export function serviceLine(
  personal: Report | null,
  server: string,
  project: string,
  now: Date,
): ServiceLine {
  const plain: ServiceLine = {
    head: NOT_READ_YET,
    headTone: null,
    containers: null,
    staleRow: false,
    dimmed: false,
    title: null,
    findingTitle: `프로그램 관리의 ${server} 탭에서 봅니다`,
  };
  const section = personal?.devices.find((d) => d.name === server);
  if (personal === null || section === undefined) return plain;

  const look = deployLook(section);
  if (look.kind === "not-asked") return plain;
  const last = lastReadAtOf(look);
  if (look.kind === "kept" && last === null && section.state !== "read") {
    // 이 화면이 모르는 장비의 낱말(constructor 같은 이름 포함)은 읽지 못함으로 적습니다.
    return { ...plain, head: lookupText(REACH_LABEL, section.state) ?? REACH_LABEL.unread };
  }
  if (look.kind === "missed" && look.last === null) {
    return { ...plain, head: REACH_LABEL.unread, title: look.reason };
  }

  // 여기서는 fresh이거나 읽은 때가 있는 missed·kept라 deploy가 있습니다.
  const deploy = section.deploy;
  if (deploy === undefined) return plain;
  const row = deploy.projects.find((p) => p.name === project);
  // 그 프로젝트의 줄이 없으면 표가 지난 값이어도 흐리지 않고 title도 없습니다.
  if (row === undefined) return plain;

  const stale = look.kind !== "fresh" && last !== null;
  const base: ServiceLine = stale
    ? { ...plain, dimmed: true, title: `${timeAgoAt(last, now)} 읽은 결과입니다` }
    : plain;
  const findings = personal.findings;

  if (!isLinkedRow(row)) {
    return {
      ...base,
      head: deploy.unsorted === 0 ? NOT_FOUND : MAYBE_NOT_FOUND,
      headTone: toneOf(findings, goneId(server, project)),
    };
  }

  const linked: ServiceLine = {
    ...base,
    head: compareCell(row.compare).head,
    headTone: toneOf(findings, mismatchId(server, project)),
    containers: containersOf(row.containers, findings, server, project),
  };
  if (!isStaleRow(deploy, row)) return linked;
  return { ...linked, staleRow: true, dimmed: true, title: staleRowNote(row, now) };
}
