import { cva, type VariantProps } from "class-variance-authority";
import type { ComponentProps } from "react";
import { cn } from "../../lib/cn";

// cva: 변형(variant)마다 class를 정해 두고, 고른 변형에 맞는 class 글을 돌려주는 함수를 만듭니다.
export const buttonVariants = cva(
  "inline-flex shrink-0 items-center justify-center gap-1.5 rounded-md font-medium whitespace-nowrap transition-colors focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent disabled:cursor-not-allowed disabled:opacity-55",
  {
    variants: {
      variant: {
        primary: "bg-accent text-accent-foreground hover:bg-accent/90",
        // aria-expanded="true"(펼쳐 둔 단추)이면 눌린 모양입니다. 탭의 고른 모양(aria-selected)과 같은 색입니다.
        secondary:
          "border border-border bg-surface text-foreground hover:bg-muted aria-expanded:border-accent/50 aria-expanded:bg-accent/10",
        ghost: "text-muted-foreground hover:bg-muted hover:text-foreground",
        danger: "border border-border bg-surface text-sev-urgent hover:bg-sev-urgent/10",
      },
      size: {
        sm: "h-7 px-2.5 text-xs",
        md: "h-8 px-3 text-[13px]",
        icon: "size-7 text-base",
      },
    },
    defaultVariants: { variant: "secondary", size: "md" },
  },
);

// ComponentProps<"button">: 보통 <button>이 받는 속성을 모두 받습니다. (onClick, disabled …)
type ButtonProps = ComponentProps<"button"> & VariantProps<typeof buttonVariants>;

// type을 주지 않으면 "button"입니다. 양식 안에서 눌러도 저절로 제출되지 않게 합니다.
export function Button({ className, variant, size, type = "button", ...props }: ButtonProps) {
  return (
    <button type={type} className={cn(buttonVariants({ variant, size }), className)} {...props} />
  );
}
