// 프로젝트 관리 화면의 계산을 모아 둔 곳입니다. 화면(컴포넌트)은 그리기만 하고, 규칙은 여기서 정합니다.
import type {
  Finding,
  ProjectSummary,
  ProjectView,
  Report,
  ReportsResponse,
  Scope,
  Severity,
  SkipReason,
  UpgradeVerdict,
} from "../types";
import { highestSeverity, timeAgo } from "./findings";

// 구분 탭 하나(개인 또는 회사)입니다. 어느 보고서의 탭인지(report)를 같이 들고 있어, 결과를 그 보고서에서 찾습니다.
export type ScopeTab = {
  key: "personal" | "company";
  scope: Scope;
  report: Report;
  projects: ProjectSummary[];
};

// 보고서 두 개에서 구분 탭 목록을 만듭니다. 프로젝트 줄이 있는 구분만 탭이 되고, 개인이 먼저입니다.
// - 개인 탭의 보고서는 personal.json입니다.
// - 회사 탭의 보고서는 local.json입니다. 프로젝트는 보고서에 적힌 순서(이름순)입니다.
export function scopeTabs(reports: ReportsResponse | null): ScopeTab[] {
  const tabs: ScopeTab[] = [];
  const sources = [
    ["personal", reports?.personal ?? null],
    ["company", reports?.local ?? null],
  ] as const;
  for (const [scope, report] of sources) {
    if (!report || report.projects.length === 0) continue;
    tabs.push({ key: scope, scope, report, projects: report.projects });
  }
  return tabs;
}

// 등록한 프로젝트 가운데 이 장비에서 점검할 수 있는 것(폴더가 있고 막히지 않은 것)입니다.
// 점검이 읽는 프로젝트를 고르는 Rust의 규칙(checkable_projects)과 같습니다.
export function checkableProjects(registered: ProjectView[]): ProjectView[] {
  return registered.filter((p) => p.path != null && p.blocked == null);
}

// 점검할 수 있는데 보고서에 아직 줄이 없는 프로젝트의 수입니다. (등록한 뒤 아직 점검하지 않은 것)
// 점검하면 읽지 못한 프로젝트도 줄을 받으므로, 줄이 없다는 것은 점검하지 않았다는 뜻입니다.
export function uncheckedCount(registered: ProjectView[], tabs: ScopeTab[]): number {
  const rows = new Set(tabs.flatMap((tab) => tab.projects.map((p) => p.name)));
  return checkableProjects(registered).filter((p) => !rows.has(p.name)).length;
}

// 점검하지 못한 프로젝트 줄에 보이는 까닭입니다. Rust의 SkipReason과 같은 이름입니다.
export const SKIP_REASON_LABEL: Record<SkipReason, string> = {
  folderMissing: "폴더를 찾을 수 없어 점검하지 못했습니다",
  remoteChanged: "등록한 원격 주소와 달라 점검하지 않았습니다",
  unreadable: "읽지 못해 점검하지 못했습니다",
  baseNotFetched: "받아 둔 기준 가지가 없어 점검하지 못했습니다",
  baseBranchMissing: "그 이름의 가지가 없어 점검하지 못했습니다",
  baseNotGit: "git 저장소가 아니라 기준 가지를 읽지 못했습니다",
  baseSubdirMissing: "기준 가지에 이 폴더가 없어 점검하지 못했습니다",
};

// 값이 없는 칸에 쓰는 표시입니다.
export const NONE = "—";

// ---- 업그레이드 열 ----
// 업그레이드·보안 판정(verdict)은 Rust가 보고서를 만들 때 정합니다(src/verdict.rs). 화면은 그 값을 글로 바꿔 보이기만 합니다.

export const UPGRADE_LABEL: Record<UpgradeVerdict, string> = {
  eol: "지원 종료",
  "new-version": "새 버전 있음",
  patch: "패치 있음",
  latest: "최신",
  unverified: "확인 못 함",
  // 확인할 런타임·프레임워크가 없습니다. ("최신"이라고 말하지 않습니다)
  none: NONE,
};

// 취약점 조회의 출처 이름입니다. Rust의 lookup::OSV와 같아야 합니다.
const SECURITY_SOURCE = "osv";

// 업그레이드가 "확인 못 함"인 이유: 하지 못한 버전 조회의 출처 이름들입니다. (취약점 조회 osv는 뺍니다)
export function missingVersionLookups(project: ProjectSummary): string[] {
  return project.verdict.unverifiedSources.filter((source) => source !== SECURITY_SOURCE);
}

// ---- 보안 열 ----

export type SecurityStatus =
  | { kind: "found"; count: number; highest: Severity; unverifiable: number | null }
  | { kind: "none"; unverifiable: number | null }
  | { kind: "unverified"; unverifiable: number | null }
  // 판정하지 않은 프로젝트입니다. —로 보입니다.
  | { kind: "unjudged"; unverifiable: number | null };

// "비공개 패키지 3개" → 3. 읽지 못하면 프로젝트의 비공개 패키지 수를 씁니다.
function unverifiableCount(findings: readonly Finding[], project: ProjectSummary): number | null {
  const note = findings.find((f) => f.id.startsWith("vuln.unverifiable:"));
  if (!note) return null;
  for (const line of note.evidence) {
    const match = /(\d+)\s*개/.exec(line);
    if (match) return Number(match[1]);
  }
  return project.packages.private;
}

// 원격 주소에 토큰이 든 프로젝트 결과의 id 앞부분입니다. Rust의 git.token-in-remote와 같아야 합니다.
const TOKEN_IN_REMOTE_PREFIX = "git.token-in-remote:";

// 보안 칸: 판정은 verdict.security를 따르고, 개수·가장 높은 등급·비공개 안내는 그 프로젝트의 finding에서 셉니다.
// 원격 주소의 토큰 결과도 취약점 결과와 함께 셉니다.
export function securityStatus(
  findings: readonly Finding[],
  project: ProjectSummary,
): SecurityStatus {
  const unverifiable = unverifiableCount(findings, project);
  const { security, unverifiedSources } = project.verdict;
  const vulns =
    security === "vulns" ? findings.filter((f) => f.id.startsWith("vuln.package:")) : [];
  const tokens = findings.filter((f) => f.id.startsWith(TOKEN_IN_REMOTE_PREFIX));
  const exposed = [...vulns, ...tokens];
  const highest = highestSeverity(exposed);
  if (highest) return { kind: "found", count: exposed.length, highest, unverifiable };
  // 판정과 finding이 맞지 않으면 "없음"이라고 말하지 않고 —로 둡니다.
  if (security === "vulns") return { kind: "unjudged", unverifiable };
  if (security === "none") return { kind: "none", unverifiable };
  // Rust는 osv를 하지 못해 unverified로 판정할 때 이유(unverifiedSources)에 osv를 넣습니다.
  // 이유가 비어 있으면 판정하지 않은 기본값입니다.
  if (unverifiedSources.includes(SECURITY_SOURCE)) return { kind: "unverified", unverifiable };
  return { kind: "unjudged", unverifiable };
}

// ---- 스택·런타임 열 ----

export function frameworkLabel(project: ProjectSummary): string {
  const first = project.stack.frameworks[0];
  return first ? `${first.name} ${first.version}` : NONE;
}

export function runtimeLabel(project: ProjectSummary): string {
  const first = project.stack.runtimes[0];
  return first ? `${first.runtime} ${first.version}` : NONE;
}

// ---- 읽은 것 ----

// 받아 온 지 이 날수보다 오래됐으면 "오래됨"으로 알립니다. 터미널(report.rs의 STALE_FETCH_DAYS)과 같은 값입니다.
export const STALE_FETCH_DAYS = 7;

const DAY_MS = 24 * 60 * 60 * 1000;

// 프로젝트 이름 아래에 보일 "읽은 것"입니다.
// text는 앞의 글, stale은 뒤에 붙는 경고 글(없으면 null), advice는 text에 붙는 title의 글(없으면 null)입니다.
export type ReadLine = { text: string; stale: string | null; advice: string | null };

const FOLDER_AS_IS = "폴더 그대로";
const FOLDER_ADVICE = "기준 가지를 알 수 없어 폴더를 읽었습니다. 기준 가지를 적으세요";
const FETCH_UNKNOWN = "받아 온 때를 알 수 없음";

// 받아 둔 지 오래됐으면 그 글을 돌려줍니다. 날수는 내림이라, 꼭 7일(과 그보다 조금 넘은 것)은 알리지 않습니다.
export function staleFetch(fetchedAt: string | null, now: Date): string | null {
  if (fetchedAt === null) return FETCH_UNKNOWN;
  const then = new Date(fetchedAt).getTime();
  if (Number.isNaN(then)) return FETCH_UNKNOWN;
  const days = Math.floor((now.getTime() - then) / DAY_MS);
  return days > STALE_FETCH_DAYS ? `받아 둔 지 ${days}일` : null;
}

// 점검한 프로젝트가 무엇을 읽었는지 한 줄로 말합니다. 점검하지 못한 줄은 null입니다.
export function readLine(project: ProjectSummary, now: Date): ReadLine | null {
  if (project.skipped) return null;
  const git = project.git;
  if (git === null) return { text: FOLDER_AS_IS, stale: null, advice: null };
  if (git.from === "folder") {
    return { text: `${FOLDER_AS_IS} (기준 가지를 알 수 없음)`, stale: null, advice: FOLDER_ADVICE };
  }
  const parts = [`기준 ${git.branch ?? NONE}`];
  if (git.head) parts.push(git.head);
  if (git.lastCommitAt) parts.push(`${timeAgo(git.lastCommitAt, now)} 커밋`);
  return {
    text: parts.join(" · "),
    stale: git.from === "remoteBase" ? staleFetch(git.fetchedAt, now) : null,
    advice: null,
  };
}
