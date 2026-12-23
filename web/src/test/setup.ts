// 모든 시험 파일 앞에 한 번 실행됩니다.
// jest-dom: toBeInTheDocument, toBeDisabled 같은 DOM 검사 함수를 expect에 더합니다.
import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { afterEach } from "vitest";

afterEach(() => {
  // 시험마다 그린 화면과 저장한 토큰, 주소의 해시를 지워 다음 시험에 남지 않게 합니다.
  cleanup();
  sessionStorage.clear();
  history.replaceState(null, "", "/");
});
