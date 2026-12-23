import { Badge } from "../components/ui/badge";
import { cn } from "../lib/cn";
import { highestSeverity, menuBadgeFindings } from "../lib/findings";
import type { Finding } from "../types";
import { MENU_ITEMS, type MenuItem, type PageId } from "./menu";

// 왼쪽 메뉴입니다. 좁은 화면에서는 위쪽에 두 줄(2×2) 가로 메뉴가 됩니다.
export function SideNav({ current, findings }: { current: PageId; findings: readonly Finding[] }) {
  return (
    <nav aria-label="메뉴" className="flex flex-col gap-2 p-3 sm:gap-1 sm:px-2.5 sm:py-3.5">
      <div className="flex min-w-0 flex-wrap items-baseline gap-x-2 px-2 sm:block sm:pb-3">
        <div className="font-bold">system-ops</div>
        <div className="text-[11px] leading-normal text-muted-foreground">
          이 장비에서만 열리는 화면 (localhost)
        </div>
      </div>
      {/* 좁은 화면: 2칸 격자. 칸(li)은 min-w-0이라 글이 길어도 넓어지지 않고, 메뉴 이름은 …으로 줄입니다. */}
      <ul className="grid grid-cols-2 gap-1 sm:flex sm:flex-col">
        {MENU_ITEMS.map((item) => (
          // key: React가 목록의 각 항목을 구별하는 값입니다. 메뉴 id는 겹치지 않습니다.
          <li
            key={item.id}
            className={cn(
              "min-w-0",
              item.id === "settings" && "sm:mt-2 sm:border-t sm:border-border sm:pt-2",
            )}
          >
            <NavLink item={item} current={item.id === current} findings={findings} />
          </li>
        ))}
      </ul>
    </nav>
  );
}

function NavLink({
  item,
  current,
  findings,
}: {
  item: MenuItem;
  current: boolean;
  findings: readonly Finding[];
}) {
  // 설정 화면(menu가 null)은 셀 결과가 없습니다.
  const counted = item.menu ? menuBadgeFindings(findings, item.menu) : [];
  const count = counted.length;
  // 배지 색은 이 메뉴에서 센 결과 중 가장 높은 등급을 따릅니다.
  const top = highestSeverity(counted);
  return (
    <a
      href={`#${item.id}`}
      aria-current={current ? "page" : undefined}
      className={cn(
        "flex min-w-0 items-center justify-between gap-2 rounded-md px-2.5 py-2 text-[13px] text-muted-foreground transition-colors hover:bg-surface hover:text-foreground focus-visible:outline-2 focus-visible:outline-accent sm:text-sm",
        current && "bg-surface font-semibold text-foreground ring-1 ring-accent/40",
      )}
    >
      <span className="truncate">{item.label}</span>
      {count > 0 && (
        <Badge variant={top ?? "neutral"}>
          <span aria-hidden="true">{count}</span>
          <span className="sr-only">조치 필요 {count}건</span>
        </Badge>
      )}
    </a>
  );
}
