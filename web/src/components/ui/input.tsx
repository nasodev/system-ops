import type { ComponentProps } from "react";
import { cn } from "../../lib/cn";

// 글 칸과 고르기 칸(Select)이 같이 쓰는 모양입니다. aria-invalid="true"이면 빨간 테두리입니다.
export const fieldClass =
  "h-8 w-full min-w-0 rounded-md border border-border bg-surface px-2.5 text-[13px] text-foreground placeholder:text-muted-foreground focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-accent disabled:cursor-not-allowed disabled:opacity-55 aria-invalid:border-sev-urgent";

// value와 onChange를 함께 주면 "제어 입력"이 됩니다. 칸의 글이 React 상태를 그대로 따릅니다.
export function Input({ className, ...props }: ComponentProps<"input">) {
  return <input className={cn(fieldClass, className)} {...props} />;
}
