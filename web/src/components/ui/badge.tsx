import { cva, type VariantProps } from "class-variance-authority";
import type { ComponentProps } from "react";
import { cn } from "../../lib/cn";

// 작은 알약 모양 표시입니다. 등급 변형 이름은 Severity 값과 같아서 <Badge variant={finding.severity}>로 씁니다.
export const badgeVariants = cva(
  "inline-flex shrink-0 items-center gap-1 rounded-full px-2 py-0.5 text-[11px] leading-4 font-medium whitespace-nowrap",
  {
    variants: {
      variant: {
        neutral: "bg-muted text-muted-foreground",
        urgent: "bg-sev-urgent/15 text-sev-urgent",
        high: "bg-sev-high/15 text-sev-high",
        medium: "bg-sev-medium/15 text-sev-medium",
        low: "bg-sev-low/15 text-sev-low",
        ok: "bg-ok/15 text-ok",
        accent: "bg-accent/12 text-accent",
        company: "bg-company/12 text-company ring-1 ring-company/40 ring-inset",
      },
    },
    defaultVariants: { variant: "neutral" },
  },
);

type BadgeProps = ComponentProps<"span"> & VariantProps<typeof badgeVariants>;

export function Badge({ className, variant, ...props }: BadgeProps) {
  return <span className={cn(badgeVariants({ variant }), className)} {...props} />;
}
