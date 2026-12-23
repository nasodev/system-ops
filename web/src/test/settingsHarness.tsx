// 등록 화면(SettingsPage) 시험에서 쓰는 틀입니다. 실제 앱처럼 설정을 /api/config에서 다시 읽어 화면에 돌려줍니다.
// 시험은 getConfig로 "서버가 지금 가진 설정"을 정하고, handle로 나머지 요청에 답합니다.
import { render } from "@testing-library/react";
import { useCallback, useState } from "react";
import { vi } from "vitest";
import { apiGet } from "../api";
import { SettingsPage } from "../pages/SettingsPage";
import type { ConfigResponse } from "../types";
import { installFakeServer, type FakeHandler } from "./fakeServer";

function Harness({
  initial,
  reportError,
}: {
  initial: ConfigResponse;
  reportError: (e: unknown) => void;
}) {
  const [config, setConfig] = useState<ConfigResponse>(initial);
  const refresh = useCallback(async () => {
    setConfig(await apiGet<ConfigResponse>("/api/config"));
  }, []);
  return <SettingsPage config={config} refresh={refresh} reportError={reportError} />;
}

export function renderSettings(
  getConfig: () => ConfigResponse,
  handle: FakeHandler = () => {
    return undefined;
  },
) {
  sessionStorage.setItem("system-ops-token", "test-token");
  const server = installFakeServer((method, path, body) => {
    const custom = handle(method, path, body);
    if (custom) return custom;
    if (method === "GET" && path === "/api/config") return { body: getConfig() };
    return undefined;
  });
  const reportError = vi.fn();
  const view = render(<Harness initial={getConfig()} reportError={reportError} />);
  // 보낸 요청의 본문입니다. 읽기(GET)는 뺍니다.
  const bodies = () =>
    server.fetchMock.mock.calls
      .filter(([, init]) => (init?.method ?? "GET") !== "GET")
      .map(([path, init]) => ({
        call: `${init?.method} ${path}`,
        body: typeof init?.body === "string" ? (JSON.parse(init.body) as unknown) : undefined,
      }));
  // 읽기 요청을 뺀, 바꾸는 요청만 모읍니다.
  const writes = () => server.calls.filter((c) => !c.startsWith("GET "));
  return { ...server, reportError, view, bodies, writes };
}
