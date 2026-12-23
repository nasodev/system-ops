// 보고서(personal.json·local.json)를 함께 다루는 도우미입니다.
import type { Finding, LookupStatus, Report, ReportsResponse } from "../types";

// 개인·회사 보고서의 결과를 한 목록으로 합칩니다. 두 보고서는 범위가 달라 겹치지 않습니다.
export function allFindings(reports: ReportsResponse | null): Finding[] {
  if (!reports) return [];
  return [...(reports.personal?.findings ?? []), ...(reports.local?.findings ?? [])];
}

// 더 최근에 만든 보고서입니다. 둘 다 없으면 null입니다.
export function latestReport(reports: ReportsResponse | null): Report | null {
  const personal = reports?.personal ?? null;
  const local = reports?.local ?? null;
  if (!personal || !local) return personal ?? local;
  return Date.parse(local.generatedAt) > Date.parse(personal.generatedAt) ? local : personal;
}

// 두 보고서의 조회 기록을 출처 이름으로 합칩니다. 보고서마다 그 범위가 쓴 출처만 들어 있기 때문입니다.
// 같은 출처가 두 보고서에 다 있으면 조회 시각(at)이 더 최근인 것을 씁니다. 같으면 앞의 것을 둡니다.
// (파일이 바뀐 시각 generatedAt은 보지 않습니다. 장비 정보만으로도 파일이 다시 쓰이기 때문입니다)
// 순서: 더 최근 보고서의 기록 순서 → 다른 보고서에만 있는 출처
export function allLookups(reports: ReportsResponse | null): LookupStatus[] {
  const latest = latestReport(reports);
  if (!latest) return [];
  const other = latest === reports?.personal ? reports?.local : reports?.personal;
  // Map은 넣은 순서를 지킵니다. 같은 출처는 자리를 그대로 두고 값만 바꿉니다.
  const bySource = new Map<string, LookupStatus>();
  for (const lookup of [...latest.lookups, ...(other?.lookups ?? [])]) {
    const kept = bySource.get(lookup.source);
    if (!kept || Date.parse(lookup.at) > Date.parse(kept.at)) bySource.set(lookup.source, lookup);
  }
  return [...bySource.values()];
}

// 머리글 "마지막 점검"에 보일 시각입니다. 그 보고서의 프로젝트 줄 가운데 가장 최근에 점검한 시각(checkedAt 중 가장 늦은 것)입니다.
// 파일이 바뀐 시각(generatedAt)은 장비 정보·플러그인만으로도 바뀌므로 쓰지 않습니다.
// 프로젝트 줄이 없으면 아직 프로젝트를 점검하지 않은 것이라 null입니다.
export function lastCheckedAt(report: Report | null | undefined): string | null {
  if (!report) return null;
  const times = report.projects.map((p) => p.checkedAt);
  if (times.length === 0) return null;
  // 가장 늦은 시각을 고릅니다. 읽을 수 없는 글은 건너뛰고, 모두 읽을 수 없으면 첫 글을 그대로 둡니다(화면은 "알 수 없음").
  let newest: string | null = null;
  for (const time of times) {
    if (Number.isNaN(Date.parse(time))) continue;
    if (newest === null || Date.parse(time) > Date.parse(newest)) newest = time;
  }
  return newest ?? times[0];
}

// 오프라인이라 조회하지 않은 출처의 오류 문구입니다. Rust의 OFFLINE_ERROR(src/net/mod.rs)와 같아야 합니다.
export const OFFLINE_ERROR = "오프라인이라 조회하지 않음";

export type LookupState = "ok" | "캐시" | "오프라인" | "실패";

// 조회 출처 하나의 상태입니다. 터미널의 `조회:` 줄과 같은 낱말을 씁니다.
export function lookupState(lookup: LookupStatus): LookupState {
  if (lookup.ok) return lookup.cached ? "캐시" : "ok";
  return lookup.error === OFFLINE_ERROR ? "오프라인" : "실패";
}

// 보고서를 불러오지 못한 상태인지 봅니다. 참이면 "점검 결과가 없습니다" 같은 빈 상태 문구를 보이지 않습니다.
// 오류 띠가 이미 이유를 알려 주기 때문입니다.
//  - API 오류(error)가 있고 불러온 보고서가 없을 때
//  - 보고서 파일을 읽지 못했다는 알림(reports.errors)이 있고 보고서가 모두(개인·회사) null일 때
export function hasLoadError(state: {
  error: string | null;
  reports: ReportsResponse | null;
}): boolean {
  const noReports = !state.reports?.personal && !state.reports?.local;
  if (!noReports) return false;
  return state.error !== null || (state.reports?.errors.length ?? 0) > 0;
}
