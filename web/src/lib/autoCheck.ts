// 화면을 열었을 때 자동으로 점검할지 정하는 계산입니다.
import type { DeviceView, ReportsResponse, StatusResponse } from "../types";

// 이 시간보다 오래된 결과는 "오래된 결과"입니다. (24시간)
export const STALE_MS = 24 * 60 * 60 * 1000;

// 두 보고서(personal.json·local.json)의 프로젝트 줄마다의 점검 시각(checkedAt)과 이 장비 구역의 triedAt 가운데
// 가장 오래된 것이 24시간보다 오래됐으면 참입니다. 파일이 바뀐 시각(generatedAt)은 보지 않습니다.
// - 이 장비 구역은 이 장비의 구분에 맞는 보고서에서 이름으로 찾습니다. 구역이 없으면 오래된 것으로 봅니다.
//   이 장비가 없으면 구역을 보지 않습니다. 프로젝트 줄도 없으면 볼 시각이 없어 점검하지 않습니다.
// - 다른 장비의 구역은 보지 않습니다. 꺼진 장비 때문에 화면을 열 때마다 점검이 돌지 않게 합니다.
// - 점검하지 못한 프로젝트 줄도 시도한 시각이 있어 그 시각으로 봅니다.
// - 읽을 수 없는 시각은 오래된 것으로 봅니다. 미래의 시각은 최근으로 봅니다.
// 이미 점검이 돌고 있거나(status.checking), 올리기가 돌고 있거나(status.updating), 상태를 모르면 거짓입니다.
export function shouldAutoCheck(
  reports: ReportsResponse | null,
  status: StatusResponse | null,
  now: Date,
  thisDevice: DeviceView | null,
): boolean {
  if (!status || status.checking || status.updating) return false;

  // 시각이 없으면 undefined나 null입니다.
  const times: (string | null | undefined)[] = [reports?.personal, reports?.local].flatMap(
    (report) => report?.projects.map((p) => p.checkedAt) ?? [],
  );
  if (thisDevice) {
    const own = thisDevice.scope === "company" ? reports?.local : reports?.personal;
    times.push(own?.devices.find((section) => section.name === thisDevice.name)?.triedAt);
  }
  if (times.length === 0) return false;

  let oldest = Infinity;
  for (const iso of times) {
    const time = iso ? Date.parse(iso) : NaN;
    if (Number.isNaN(time)) return true;
    oldest = Math.min(oldest, time);
  }
  return now.getTime() - oldest > STALE_MS;
}
