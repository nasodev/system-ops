// 화면을 열었을 때 결과가 오래됐으면 자동으로 점검을 한 번 부릅니다. 점검 중이면 true를 돌려줍니다.
import { useEffect, useRef, useState } from "react";
import { shouldAutoCheck } from "../lib/autoCheck";
import { thisDeviceOf } from "../lib/devices";
import { hasLoadError } from "../lib/reports";
import type { ReportsApi } from "./useReports";

export function useAutoCheck(data: ReportsApi): boolean {
  const [running, setRunning] = useState(false);
  // 한 번 정했으면 다시 정하지 않습니다. (useRef: 바꿔도 화면을 다시 그리지 않는 상자)
  // 보고서를 다시 불러오거나 화면을 옮겨도, 개발 모드의 이중 실행(StrictMode)에서도 한 번만 부릅니다.
  const decided = useRef(false);
  const { loaded, reports, config, status, error, needsToken, runCheck, updates } = data;

  // 처음 불러오기(보고서·상태)가 끝난 때 한 번 정합니다. deps에 값이 많지만 decided가 두 번째부터 막습니다.
  // 올리기가 돌거나 따라가는 동안에는 정하지 않고, 끝난 뒤에 한 번 정합니다. (설계 7.6)
  useEffect(() => {
    if (!loaded || decided.current || updates.busy) return;
    decided.current = true;

    // 불러오기에 실패했으면 부르지 않습니다. 프로젝트가 없어도 이 장비와 플러그인을 점검하므로 부릅니다.
    if (needsToken || error !== null || hasLoadError({ error, reports })) return;
    if (!shouldAutoCheck(reports, status, new Date(), thisDeviceOf(config))) return;

    // 온라인 점검입니다. 본문이 {}이면 서버의 기본값(모든 프로젝트, 오프라인 아님)입니다.
    void (async () => {
      setRunning(true);
      await runCheck({});
      setRunning(false);
    })();
  }, [loaded, reports, config, status, error, needsToken, runCheck, updates.busy]);

  return running;
}
