import type { ComponentProps } from "react";
import { cn } from "../../lib/cn";
import { fieldClass } from "./input";

// 브라우저 기본 <select>에 모양만 입힙니다. 고를 값은 <option>으로 children에 넣습니다.
export function Select({ className, ...props }: ComponentProps<"select">) {
  return (
    <span className="relative inline-flex w-full min-w-0">
      <select className={cn(fieldClass, "appearance-none pr-7", className)} {...props} />
      <svg
        aria-hidden="true"
        viewBox="0 0 16 16"
        className="pointer-events-none absolute top-1/2 right-2 size-3.5 -translate-y-1/2 text-muted-foreground"
      >
        <path d="M4 6l4 4 4-4" fill="none" stroke="currentColor" strokeWidth="1.6" />
      </svg>
    </span>
  );
}
