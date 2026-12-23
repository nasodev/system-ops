import { cva, type VariantProps } from "class-variance-authority";
import type { ComponentProps, ReactNode } from "react";
import { cn } from "../../lib/cn";

// 가로 띠 알림입니다. error는 빨강, warning은 호박, info는 강조색, company는 회사 범위 보라, neutral은 회색입니다.
export const bannerVariants = cva(
  "flex items-start gap-2.5 rounded-lg border px-3 py-2.5 text-[13px] leading-relaxed",
  {
    variants: {
      tone: {
        info: "border-accent/30 bg-accent/8",
        warning: "border-sev-medium/40 bg-sev-medium/10",
        error: "border-sev-urgent/40 bg-sev-urgent/10",
        company: "border-company/45 bg-company/8",
        neutral: "border-border bg-muted text-muted-foreground",
      },
    },
    defaultVariants: { tone: "info" },
  },
);

type BannerProps = ComponentProps<"div"> &
  VariantProps<typeof bannerVariants> & {
    // 앞에 붙는 작은 표시입니다. 예: "🔒", <Spinner />
    icon?: ReactNode;
    // 주면 오른쪽에 닫기(×) 단추가 생깁니다.
    onDismiss?: () => void;
  };

// 화면 읽기 프로그램용 역할: 오류는 바로 읽는 alert, 안내·경고는 차례가 되면 읽는 status입니다.
function liveRole(tone: BannerProps["tone"]): "alert" | "status" | undefined {
  if (tone === "error") return "alert";
  if (tone === "warning" || tone === "info" || tone == null) return "status";
  return undefined;
}

export function Banner({ tone, icon, onDismiss, className, children, ...props }: BannerProps) {
  return (
    <div role={liveRole(tone)} className={cn(bannerVariants({ tone }), className)} {...props}>
      {icon && (
        <span aria-hidden="true" className="mt-0.5 flex shrink-0 items-center">
          {icon}
        </span>
      )}
      <div className="min-w-0 flex-1 break-words">{children}</div>
      {onDismiss && (
        <button
          type="button"
          aria-label="닫기"
          onClick={onDismiss}
          className="-my-0.5 shrink-0 rounded px-1 text-base leading-5 text-muted-foreground hover:text-foreground focus-visible:outline-2 focus-visible:outline-accent"
        >
          ×
        </button>
      )}
    </div>
  );
}
