import { cn } from "../../lib/cn";

// 돌아가는 표시입니다. label을 주면 화면 읽기 프로그램이 그 글을 읽고, 없으면 꾸밈으로 보고 숨깁니다.
export function Spinner({ label, className }: { label?: string; className?: string }) {
  return (
    <span
      role={label ? "status" : undefined}
      aria-label={label}
      aria-hidden={label ? undefined : true}
      className={cn(
        "inline-block size-3.5 shrink-0 animate-spin rounded-full border-2 border-current border-r-transparent",
        className,
      )}
    />
  );
}
