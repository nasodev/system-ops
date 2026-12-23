import type { ComponentProps } from "react";
import { cn } from "../../lib/cn";

// 표는 자기 상자 안에서만 가로로 스크롤합니다. 좁은 화면에서도 페이지 전체가 옆으로 밀리지 않습니다.
// 칸 글은 줄바꿈하지 않습니다(whitespace-nowrap). 긴 글은 상세 화면에서 보여 주세요.
// relative: 칸 안의 position:absolute 요소(화면 읽기용 sr-only 글 등)도 이 상자 안에 가둡니다.
// 이것이 없으면 그런 요소는 스크롤 상자를 건너뛰고 페이지 기준으로 놓여, 페이지 전체에 가로 스크롤이 생깁니다.
export function Table({ className, ...props }: ComponentProps<"table">) {
  return (
    <div className="relative w-full overflow-x-auto rounded-lg border border-border bg-surface">
      <table className={cn("w-full border-collapse text-[13px]", className)} {...props} />
    </div>
  );
}

export function TableHeader({ className, ...props }: ComponentProps<"thead">) {
  return <thead className={cn("bg-muted", className)} {...props} />;
}

export function TableBody(props: ComponentProps<"tbody">) {
  return <tbody {...props} />;
}

export function TableRow({ className, ...props }: ComponentProps<"tr">) {
  return <tr className={cn("border-b border-border last:border-b-0", className)} {...props} />;
}

export function TableHead({ className, ...props }: ComponentProps<"th">) {
  return (
    <th
      className={cn(
        "px-3 py-2 text-left text-xs font-medium whitespace-nowrap text-muted-foreground",
        className,
      )}
      {...props}
    />
  );
}

export function TableCell({ className, ...props }: ComponentProps<"td">) {
  return <td className={cn("px-3 py-2 align-middle whitespace-nowrap", className)} {...props} />;
}
