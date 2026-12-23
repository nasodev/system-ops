// 등록 화면 위쪽의 안내 띠가 드는 서버 이름입니다.
// 등록하지 않은 것의 등록 화면으로 링크를 누를 때 이름을 적어 두고, 등록 화면에 있는 동안만 내놓습니다.
// 주소(#settings)에 값을 붙이지 않고 화면 안의 상태로 건넵니다. 그래서 주소를 직접 쳐서 들어오면 띠가 없습니다.
import { createContext, useCallback, useState } from "react";
import type { PageId } from "../layout/menu";

// 링크가 누를 때 부르는 함수입니다. 감싸는 것이 없으면 아무 일도 하지 않습니다.
export const RegisterGuideContext = createContext<(server: string) => void>(() => {});

export function useRegisterGuide(page: PageId): {
  server: string | null;
  show: (server: string) => void;
  dismiss: () => void;
} {
  const [server, setServer] = useState<string | null>(null);
  // 마지막으로 본 화면입니다. 등록 화면을 떠나면 이름을 비웁니다.
  const [lastPage, setLastPage] = useState<PageId>(page);
  // 그리는 중에 화면이 바뀐 것을 보고 상태를 고칩니다(React 문서의 "prop이 바뀔 때 상태 고치기" 꼴).
  if (page !== lastPage) {
    setLastPage(page);
    if (page !== "settings") setServer(null);
  }
  const show = useCallback((name: string) => setServer(name), []);
  const dismiss = useCallback(() => setServer(null), []);
  return { server: page === "settings" ? server : null, show, dismiss };
}
