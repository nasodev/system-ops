import type { ReactNode } from "react";

export const NO_REPORTS_MESSAGE = "아직 점검 결과가 없습니다. 지금 점검을 눌러 주세요";

// 보여 줄 것이 없을 때의 점선 상자입니다.
export function EmptyState({ children }: { children: ReactNode }) {
  return (
    <div className="rounded-lg border border-dashed border-border px-4 py-10 text-center text-[13px] text-muted-foreground">
      {children}
    </div>
  );
}
