// 주소의 해시(#programs, #plugins, #projects, #settings)로 지금 메뉴를 고릅니다.
// 메뉴 링크는 <a href="#plugins">라서, 누르면 해시가 바뀌고 hashchange가 일어납니다.
import { useEffect, useState } from "react";
import { pageFromHash, type PageId } from "../layout/menu";

export function useHashRoute(): PageId {
  // useState에 함수를 주면 처음 그릴 때 한 번만 불러 첫 값을 정합니다.
  const [page, setPage] = useState<PageId>(() => pageFromHash(location.hash));

  // 해시가 바뀔 때마다 메뉴를 다시 고릅니다. (deps []: 화면이 처음 붙을 때 한 번만 듣기를 붙입니다)
  useEffect(() => {
    const onHashChange = () => setPage(pageFromHash(location.hash));
    window.addEventListener("hashchange", onHashChange);
    return () => window.removeEventListener("hashchange", onHashChange);
  }, []);

  return page;
}
