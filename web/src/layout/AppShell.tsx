import type { ReactNode } from "react";

// 화면 틀입니다.
// - 넓은 화면(641px 이상): 왼쪽 메뉴(200px) + 오른쪽 본문. 메뉴는 스크롤해도 제자리에 있습니다.
// - 좁은 화면(640px 이하): 위쪽 가로 메뉴 + 아래 본문
// min-w-0: 그리드 칸이 안의 긴 표 때문에 넓어지지 않게 합니다. (표는 자기 상자 안에서 스크롤)
export function AppShell({
  nav,
  header,
  children,
}: {
  nav: ReactNode;
  header: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="min-h-dvh sm:grid sm:grid-cols-[200px_minmax(0,1fr)]">
      <aside className="border-b border-border bg-muted sm:sticky sm:top-0 sm:h-dvh sm:overflow-y-auto sm:border-r sm:border-b-0">
        {nav}
      </aside>
      <div className="flex min-w-0 flex-col">
        {header}
        <main className="min-w-0 flex-1 px-4 py-4 sm:px-5 sm:py-5">{children}</main>
      </div>
    </div>
  );
}
