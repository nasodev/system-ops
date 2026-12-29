// 화면 전체가 쓰는 데이터(보고서·설정·상태)를 불러오고, 점검을 부르는 훅입니다.
// (훅: use로 시작하는 함수로, 컴포넌트 안에서 상태와 효과를 묶어 다시 쓰게 해 줍니다)
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  ApiError,
  apiGet,
  apiSend,
  captureTokenFromHash,
  errorMessage,
  sendsInFlight,
  type CheckRequest,
} from "../api";
import { DISCONNECTED_NOTICE, type UpdatesApi } from "../lib/update";
import type { CheckResponse, ConfigResponse, ReportsResponse, StatusResponse } from "../types";
import { MAX_STATUS_FAILURES, POLL_MS, isUnauthorized, sleep } from "./polling";
import { useUpdates, type UpdatesHost } from "./useUpdates";

// 시험들이 이 모듈에서 가져오는 상태 묻기의 간격과 실패 한도입니다. 값은 polling.ts에 있습니다.
export { MAX_STATUS_FAILURES, POLL_MS };
export const BUSY_MESSAGE = "점검이 이미 돌고 있습니다";

export type ReportsApi = {
  reports: ReportsResponse | null;
  config: ConfigResponse | null;
  status: StatusResponse | null;
  // 처음 불러오기가 끝났는지 (성공·실패 모두)
  loaded: boolean;
  // 점검 중인지 (이 화면이 부른 점검이거나, 이미 돌던 점검을 기다리는 중)
  checking: boolean;
  // 마지막 점검 응답의 경고 (경로는 서버가 가려서 보냅니다)
  warnings: string[];
  // 위쪽 빨간 띠에 보일 오류 문구 (서버의 한국어 문구 그대로)
  error: string | null;
  // 위쪽 안내 띠에 보일 문구 (예: 점검이 이미 돌고 있습니다)
  notice: string | null;
  // 토큰이 없거나 틀렸는지 (401). 참이면 주소를 다시 열라는 화면을 보입니다.
  needsToken: boolean;
  refresh: () => Promise<void>;
  // 다른 화면(설정 등)에서 난 오류를 위쪽 띠로 보냅니다. 401이면 주소를 다시 열라는 화면으로 바뀝니다.
  reportError: (e: unknown) => void;
  // 점검을 부릅니다. 끝나면 보고서를 다시 불러옵니다. 실패하거나 다른 점검을 기다렸으면 null입니다.
  runCheck: (opts?: CheckRequest) => Promise<CheckResponse | null>;
  dismissError: () => void;
  // 화면의 올리기 상태. 탭과 메뉴를 옮겨도 남습니다.
  updates: UpdatesApi;
};

// 세 API를 함께 부릅니다. 하나가 실패해도 나머지 결과는 남깁니다. (allSettled: 모두 끝날 때까지 기다림)
// 상태는 바꾸지 않고 결과만 돌려줍니다. 상태는 훅 안의 applyLoad가 바꿉니다.
function fetchAll() {
  return Promise.allSettled([
    apiGet<ReportsResponse>("/api/reports"),
    apiGet<ConfigResponse>("/api/config"),
    apiGet<StatusResponse>("/api/status"),
  ]);
}

type LoadResults = Awaited<ReturnType<typeof fetchAll>>;

export function useReports(): ReportsApi {
  const [reports, setReports] = useState<ReportsResponse | null>(null);
  const [config, setConfig] = useState<ConfigResponse | null>(null);
  const [status, setStatus] = useState<StatusResponse | null>(null);
  const [loaded, setLoaded] = useState(false);
  const [checking, setChecking] = useState(false);
  const [warnings, setWarnings] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [needsToken, setNeedsToken] = useState(false);

  // useRef: 다시 그려도 값이 남지만, 바꿔도 화면을 다시 그리지 않는 상자입니다.
  // alive: 화면이 닫혔으면 상태 묻기를 멈춥니다. busy: 점검 요청이 겹치지 않게 합니다.
  const alive = useRef(true);
  const busy = useRef(false);
  // loads: 전체 다시 읽기(처음 불러오기와 load)의 차례 번호입니다. 그보다 먼저 보낸 조용한 설정 읽기의 답은 버립니다.
  const loads = useRef(0);

  // 오류 하나를 화면 상태로 바꿉니다. 401은 빨간 띠가 아니라 주소를 다시 열라는 화면입니다.
  const showError = useCallback((e: unknown) => {
    if (isUnauthorized(e)) {
      setNeedsToken(true);
    } else {
      setError(errorMessage(e));
    }
  }, []);

  // fetchAll의 결과를 화면 상태에 넣습니다. 받은 것은 보여 주고, 실패는 오류 띠나 토큰 화면으로 보냅니다.
  // 새 상태(StatusResponse)를 돌려줍니다. 못 받았으면 null입니다.
  // (useCallback: 함수를 한 번만 만들어 두어, 이 함수를 deps로 쓰는 useEffect가 다시 돌지 않게 합니다)
  const applyLoad = useCallback((results: LoadResults): StatusResponse | null => {
    const [nextReports, nextConfig, nextStatus] = results;
    if (nextReports.status === "fulfilled") setReports(nextReports.value);
    // 설정을 다시 읽다 실패하면 지난 설정을 버립니다. 남겨 두면 화면이 지금과 다른 장비 목록으로 탭과 등록 안내를 그립니다.
    setConfig(nextConfig.status === "fulfilled" ? nextConfig.value : null);
    if (nextStatus.status === "fulfilled") setStatus(nextStatus.value);

    const failures = [nextReports, nextConfig, nextStatus].flatMap((r) =>
      r.status === "rejected" ? [r.reason as unknown] : [],
    );
    const unauthorized = failures.some(isUnauthorized);
    setNeedsToken(unauthorized);
    setError(unauthorized || failures.length === 0 ? null : errorMessage(failures[0]));
    // 다시 읽기가 성공하면 화면 서버와 끊겼다는 띠를 내립니다. 실패하는 동안은 남깁니다(그 띠는 오류가 아니라 알림입니다).
    if (failures.length === 0) setNotice((now) => (now === DISCONNECTED_NOTICE ? null : now));
    setLoaded(true);
    return nextStatus.status === "fulfilled" ? nextStatus.value : null;
  }, []);

  const load = useCallback(async () => {
    loads.current += 1;
    return applyLoad(await fetchAll());
  }, [applyLoad]);

  // 올리기 상태가 쓰는 것입니다: 살아 있는지, 다시 읽기, 401의 토큰 화면, 띠 고치기, 점검이 도는지.
  const host = useMemo<UpdatesHost>(
    () => ({
      alive,
      reload: load,
      unauthorized: () => setNeedsToken(true),
      setNotice,
      checkBusy: () => busy.current,
    }),
    [load],
  );
  const updates = useUpdates(host);
  const { clear: clearUpdates, follow: followUpdate } = updates;

  // 다른 곳에서 돌고 있는 점검이 끝날 때까지 2초마다 상태를 묻고, 끝나면 다시 불러옵니다.
  // 상태 묻기가 실패해도 연달아 MAX_STATUS_FAILURES번이 될 때까지는 계속 묻습니다. 401(토큰)은 다시 물어도 낫지 않아 바로 멈춥니다.
  const followRunningCheck = useCallback(async () => {
    setNotice(BUSY_MESSAGE);
    try {
      let failures = 0;
      for (;;) {
        await sleep(POLL_MS);
        if (!alive.current) return;
        let next: StatusResponse;
        try {
          next = await apiGet<StatusResponse>("/api/status");
        } catch (e) {
          failures += 1;
          // throw: 바깥 catch로 넘겨 오류를 보이고 기다리기를 멈춥니다.
          if (isUnauthorized(e) || failures >= MAX_STATUS_FAILURES) throw e;
          continue;
        }
        failures = 0;
        setStatus(next);
        if (!next.checking) break;
      }
      await load();
    } catch (e) {
      showError(e);
    } finally {
      // 제 글일 때만 내립니다. 그 사이에 올라온 다른 띠(올리기, 끊김)는 남깁니다.
      setNotice((now) => (now === BUSY_MESSAGE ? null : now));
    }
  }, [load, showError]);

  // 점검 하나를 다루는 동안(부르기·기다리기) 점검 중으로 표시하고, 다른 점검 요청은 무시합니다.
  const exclusive = useCallback(async <T>(work: () => Promise<T>): Promise<T | null> => {
    if (busy.current) return null;
    busy.current = true;
    setChecking(true);
    try {
      return await work();
    } finally {
      busy.current = false;
      setChecking(false);
    }
  }, []);

  const runCheck = useCallback(
    (opts: CheckRequest = {}) =>
      exclusive(async () => {
        setError(null);
        try {
          const result = await apiSend<CheckResponse>("POST", "/api/check", opts);
          setWarnings(result.warnings);
          await load();
          // 이 탭이 돌린 점검이 결과를 받았을 때만 줄마다의 올리기 글을 지웁니다.
          // 새 보고서를 받은 뒤에 지워, 그 사이에 옛 보고서의 줄에 단추가 다시 보이지 않게 합니다.
          clearUpdates();
          return result;
        } catch (e) {
          // 409: 이미 다른 점검이 돌고 있습니다. 그 점검이 끝나기를 기다렸다가 결과를 다시 불러옵니다.
          if (e instanceof ApiError && e.status === 409) {
            await followRunningCheck();
          } else {
            showError(e);
          }
          return null;
        }
      }),
    [exclusive, followRunningCheck, load, showError, clearUpdates],
  );

  const refresh = useCallback(async () => {
    await load();
  }, [load]);

  const dismissError = useCallback(() => setError(null), []);

  // 화면이 처음 붙을 때 한 번 불러옵니다. 그때 이미 점검 중이거나 올리는 중이면 끝날 때까지 기다립니다.
  // 상태는 응답이 온 뒤(then 안)에서만 바꿉니다. 효과 본문에서 바로 바꾸면 화면을 한 번 더 그리게 됩니다.
  // (deps의 함수들은 useCallback으로 고정돼 있어, 이 효과는 다시 돌지 않습니다)
  // (돌려주는 함수는 화면이 떨어질 때 불리는 정리 함수입니다)
  useEffect(() => {
    alive.current = true;
    loads.current += 1;
    void fetchAll().then((results) => {
      const next = applyLoad(results);
      if (next?.checking) void exclusive(followRunningCheck);
      if (next?.updating) void followUpdate();
    });
    return () => {
      alive.current = false;
    };
  }, [applyLoad, exclusive, followRunningCheck, followUpdate]);

  // 같은 탭에서 새 주소(#token=…)를 열면 페이지가 다시 열리지 않고 hashchange만 일어납니다.
  // 그때 새 토큰을 받아 다시 불러옵니다. (deps [load]: load는 바뀌지 않으므로 듣기는 한 번만 붙습니다)
  useEffect(() => {
    const onHashChange = () => {
      if (captureTokenFromHash()) void load();
    };
    window.addEventListener("hashchange", onHashChange);
    return () => window.removeEventListener("hashchange", onHashChange);
  }, [load]);

  // 다른 창(터미널 등)에 다녀와 화면이 다시 보이면 설정만 조용히 다시 읽습니다. (터미널에서 바꾼 업데이트 방식이 화면에 오게)
  // 점검이 도는 동안, 저장하는 요청이 가는 동안, 수정·확인 창이 열려 있는 동안에는 읽지 않습니다.
  // 실패하면 지금 값을 그대로 두고(오류 띠도 세우지 않습니다), 그 사이에 전체 다시 읽기가 시작됐으면 늦게 온 답을 버립니다.
  useEffect(() => {
    const onVisibilityChange = () => {
      if (document.visibilityState !== "visible") return;
      if (busy.current || sendsInFlight() !== 0) return;
      if (document.querySelector('[role="dialog"]') !== null) return;
      const asked = loads.current;
      void apiGet<ConfigResponse>("/api/config").then(
        (next) => {
          if (alive.current && loads.current === asked) setConfig(next);
        },
        () => {},
      );
    };
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => document.removeEventListener("visibilitychange", onVisibilityChange);
  }, []);

  return {
    reports,
    config,
    status,
    loaded,
    checking,
    warnings,
    error,
    notice,
    needsToken,
    refresh,
    reportError: showError,
    runCheck,
    dismissError,
    updates,
  };
}
