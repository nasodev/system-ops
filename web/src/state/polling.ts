// 점검과 올리기가 상태를 물으며 기다릴 때 함께 쓰는 값과 함수입니다.
// useReports.ts와 useUpdates.ts가 모두 여기서 가져와, 두 모듈이 서로를 가져오지 않습니다.
import { ApiError } from "../api";

// 다른 점검이 돌고 있을 때 상태를 묻는 간격입니다.
export const POLL_MS = 2000;
// 상태 묻기가 연달아 이만큼 실패하면 기다리기를 멈추고 오류를 보입니다. 한 번의 일시적인 실패로는 멈추지 않습니다.
export const MAX_STATUS_FAILURES = 3;

export function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

export function isUnauthorized(e: unknown): boolean {
  return e instanceof ApiError && e.status === 401;
}
