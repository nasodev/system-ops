import { cva, type VariantProps } from "class-variance-authority";
import { createContext, use, useId, type KeyboardEvent, type ReactNode } from "react";
import { cn } from "../../lib/cn";

// 탭 묶음입니다. 고른 탭(value)은 부모가 상태로 들고, 바뀌면 onValueChange로 알려 줍니다.
//   <Tabs value={tab} onValueChange={setTab}>
//     <TabsList><TabsTrigger value="a">A</TabsTrigger> …</TabsList>
//     <TabsContent value="a">…</TabsContent>
//   </Tabs>

type TabsContextValue = { value: string; onValueChange: (value: string) => void; baseId: string };

// Context: 컴포넌트 트리 아래로 값을 props 없이 건네는 통로입니다. Tabs가 넣고, Trigger·Content가 꺼냅니다.
const TabsContext = createContext<TabsContextValue | null>(null);

function useTabs(): TabsContextValue {
  const context = use(TabsContext);
  if (!context) throw new Error("TabsTrigger와 TabsContent는 Tabs 안에 두어야 합니다");
  return context;
}

// 탭 값에 공백·한글이 있어도 HTML id로 쓸 수 있게 바꿉니다.
function idPart(value: string): string {
  return encodeURIComponent(value).replace(/[%.]/g, "_");
}

type TabsProps = {
  value: string;
  onValueChange: (value: string) => void;
  className?: string;
  children: ReactNode;
};

export function Tabs({ value, onValueChange, className, children }: TabsProps) {
  // useId: 화면마다 겹치지 않는 id를 만듭니다. 탭과 내용 칸을 aria로 잇는 데 씁니다.
  const baseId = useId();
  return (
    <TabsContext value={{ value, onValueChange, baseId }}>
      <div className={className}>{children}</div>
    </TabsContext>
  );
}

// 왼쪽·오른쪽 화살표로 옆 탭으로 옮겨 고릅니다.
function moveWithArrows(event: KeyboardEvent<HTMLDivElement>) {
  if (event.key !== "ArrowRight" && event.key !== "ArrowLeft") return;
  const tabs = [
    ...event.currentTarget.querySelectorAll<HTMLButtonElement>('[role="tab"]:not(:disabled)'),
  ];
  const index = tabs.findIndex((tab) => tab === document.activeElement);
  if (index < 0) return;
  const step = event.key === "ArrowRight" ? 1 : -1;
  const next = tabs[(index + step + tabs.length) % tabs.length];
  event.preventDefault();
  next.focus();
  next.click();
}

export function TabsList({ className, children }: { className?: string; children: ReactNode }) {
  return (
    <div
      role="tablist"
      onKeyDown={moveWithArrows}
      className={cn("flex flex-wrap gap-1.5", className)}
    >
      {children}
    </div>
  );
}

// tone="company": 회사 범위 탭(보라 테두리). 🔒 같은 표시는 children에 넣습니다.
export const tabsTriggerVariants = cva(
  "inline-flex max-w-full min-w-0 items-center gap-1.5 rounded-md border px-3 py-1.5 text-[13px] whitespace-nowrap transition-colors focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent",
  {
    variants: {
      tone: {
        default:
          "border-border text-muted-foreground hover:text-foreground aria-selected:border-accent/50 aria-selected:bg-accent/10 aria-selected:font-semibold aria-selected:text-foreground",
        company:
          "border-company/40 text-company hover:bg-company/5 aria-selected:border-company aria-selected:bg-company/12 aria-selected:font-semibold",
      },
    },
    defaultVariants: { tone: "default" },
  },
);

type TabsTriggerProps = VariantProps<typeof tabsTriggerVariants> & {
  value: string;
  className?: string;
  children: ReactNode;
};

export function TabsTrigger({ value, tone, className, children }: TabsTriggerProps) {
  const tabs = useTabs();
  const selected = tabs.value === value;
  return (
    <button
      type="button"
      role="tab"
      id={`${tabs.baseId}-tab-${idPart(value)}`}
      aria-controls={`${tabs.baseId}-panel-${idPart(value)}`}
      aria-selected={selected}
      // 고른 탭만 Tab 키로 닿고, 나머지는 화살표로 옮깁니다.
      tabIndex={selected ? 0 : -1}
      onClick={() => tabs.onValueChange(value)}
      className={cn(tabsTriggerVariants({ tone }), className)}
    >
      {children}
    </button>
  );
}

export function TabsContent({
  value,
  className,
  children,
}: {
  value: string;
  className?: string;
  children: ReactNode;
}) {
  const tabs = useTabs();
  if (tabs.value !== value) return null;
  return (
    <div
      role="tabpanel"
      id={`${tabs.baseId}-panel-${idPart(value)}`}
      aria-labelledby={`${tabs.baseId}-tab-${idPart(value)}`}
      className={cn("mt-3", className)}
    >
      {children}
    </div>
  );
}
