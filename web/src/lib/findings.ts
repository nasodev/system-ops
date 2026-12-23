// 점검 결과(finding)를 화면에 맞게 세고, 묶고, 이름 붙이는 도우미입니다.
// 화면 어디서나 같은 규칙을 쓰도록 여기 한곳에 둡니다.
import type { Finding, Menu, Severity } from "../types";

// 등급의 크기입니다. 클수록 급합니다. (Rust의 Severity 순서와 같습니다: low < medium < high < urgent)
const SEVERITY_RANK: Record<Severity, number> = { low: 0, medium: 1, high: 2, urgent: 3 };

const SEVERITY_LABEL: Record<Severity, string> = {
  urgent: "긴급",
  high: "높음",
  medium: "보통",
  low: "낮음",
};

export function severityLabel(severity: Severity): string {
  return SEVERITY_LABEL[severity];
}

// 조치가 필요한 결과인지 봅니다. low는 참고용이라 세지 않습니다.
export function isActionable(finding: Finding): boolean {
  return finding.severity !== "low";
}

// 메뉴 옆 배지가 세는 결과입니다: 그 메뉴에서 조치가 필요한 결과.
// 프로젝트 관리는 프로젝트 줄에 보이는 결과만 셉니다. 프로젝트가 없는 결과(예: lookup.failed 공개 정보 조회 실패)는
// 어느 줄에도 없으므로 뺍니다. 조회 실패는 위쪽 머리글의 조회 줄에 보입니다.
// 프로그램·플러그인 결과는 그대로 셉니다.
export function menuBadgeFindings(findings: readonly Finding[], menu: Menu): Finding[] {
  return findings.filter(
    (f) => f.menu === menu && isActionable(f) && (menu !== "project" || f.project !== null),
  );
}

// 메뉴(프로그램·플러그인·프로젝트)마다 조치가 필요한 결과의 개수입니다. 메뉴 옆 배지에 씁니다.
export function actionableCount(findings: readonly Finding[], menu: Menu): number {
  return menuBadgeFindings(findings, menu).length;
}

// 가장 높은 등급입니다. 결과가 없으면 null입니다.
export function highestSeverity(findings: readonly Finding[]): Severity | null {
  let highest: Severity | null = null;
  for (const f of findings) {
    if (highest === null || SEVERITY_RANK[f.severity] > SEVERITY_RANK[highest]) {
      highest = f.severity;
    }
  }
  return highest;
}

// 문자열을 글자 코드 순으로 비교합니다. (Rust의 문자열 비교와 같은 순서라 터미널 목록과 순서가 같습니다)
function compareText(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

// 등급 높은 순 → id 순으로 정렬한 새 목록을 돌려줍니다. 원래 목록은 그대로 둡니다.
export function sortFindings(findings: readonly Finding[]): Finding[] {
  return [...findings].sort(
    (a, b) => SEVERITY_RANK[b.severity] - SEVERITY_RANK[a.severity] || compareText(a.id, b.id),
  );
}

// 한 프로젝트의 결과 묶음입니다.
export type ProjectFindings = {
  project: string;
  findings: Finding[];
};

// 묶음을 찾는 열쇠입니다. 이름이 없는 것(null)과 이름이 겹치지 않도록 JSON으로 만듭니다.
export function projectKey(project: string | null): string {
  return JSON.stringify(project);
}

// 프로젝트 줄에 딸린 결과를 프로젝트 이름별로 묶습니다. (프로젝트 이름은 모든 프로젝트에서 하나뿐입니다)
// 프로젝트가 없는 결과와 프로젝트 메뉴가 아닌 결과(플러그인 이름이 project 칸에 있는 것 등)는 묶음에 들지 않습니다.
// - 묶음 안: 등급 높은 순 → id 순
// - 묶음 순서: 프로젝트 이름 순 (Map은 넣은 순서를 지킵니다)
export function groupFindingsByProject(findings: readonly Finding[]): Map<string, ProjectFindings> {
  const buckets = new Map<string, ProjectFindings>();
  for (const f of findings) {
    if (f.menu !== "project" || f.project === null) continue;
    const key = projectKey(f.project);
    const bucket = buckets.get(key);
    if (bucket) {
      bucket.findings.push(f);
    } else {
      buckets.set(key, { project: f.project, findings: [f] });
    }
  }

  const sorted = [...buckets.values()].sort((a, b) => compareText(a.project, b.project));
  const result = new Map<string, ProjectFindings>();
  for (const bucket of sorted) {
    result.set(projectKey(bucket.project), {
      ...bucket,
      findings: sortFindings(bucket.findings),
    });
  }
  return result;
}

const MINUTE = 60 * 1000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

// 지난 시간을 짧은 한국어로 씁니다: 방금, N분 전, N시간 전, N일 전
// 미래 시각(시계 차이)은 방금으로, 읽을 수 없는 값은 알 수 없음으로 씁니다.
export function timeAgo(iso: string, now: Date): string {
  const then = new Date(iso).getTime();
  if (Number.isNaN(then)) return "알 수 없음";
  const elapsed = now.getTime() - then;
  if (elapsed < MINUTE) return "방금";
  if (elapsed < HOUR) return `${Math.floor(elapsed / MINUTE)}분 전`;
  if (elapsed < DAY) return `${Math.floor(elapsed / HOUR)}시간 전`;
  return `${Math.floor(elapsed / DAY)}일 전`;
}
