import { cva, type VariantProps } from "class-variance-authority";
import { useEffect, useId, useRef, type KeyboardEvent, type ReactNode } from "react";
import { createPortal } from "react-dom";

// 화면 안 대화상자입니다. 확인 묻기(size="sm")와 상세 보기(size="lg")에 씁니다.
// - Esc나 바깥(어두운 곳)을 누르면 onClose를 부릅니다.
// - 열리면 대화상자로 초점을 옮기고, Tab 키가 대화상자 안에서만 돌며, 닫히면 원래 자리로 돌아갑니다.
// (createPortal: 컴포넌트 위치와 상관없이 document.body 바로 아래에 그려, 다른 상자에 잘리지 않게 합니다)

const FOCUSABLE =
  'a[href], button:not(:disabled), input:not(:disabled), select:not(:disabled), textarea:not(:disabled), [tabindex]:not([tabindex="-1"])';

export const dialogVariants = cva(
  "max-h-[85dvh] w-full overflow-y-auto rounded-lg border border-border bg-surface p-5 shadow-xl outline-none",
  {
    variants: { size: { sm: "max-w-md", lg: "max-w-3xl" } },
    defaultVariants: { size: "sm" },
  },
);

type DialogProps = VariantProps<typeof dialogVariants> & {
  open: boolean;
  onClose: () => void;
  title: ReactNode;
  description?: ReactNode;
  children?: ReactNode;
  // 아래쪽 단추 자리입니다. 예: <Button onClick={onClose}>취소</Button><Button variant="danger">삭제</Button>
  footer?: ReactNode;
};

// Tab 키가 대화상자 밖으로 나가지 않게, 끝에서 처음으로(Shift+Tab이면 처음에서 끝으로) 돌립니다.
function trapFocus(event: KeyboardEvent<HTMLDivElement>) {
  const items = [...event.currentTarget.querySelectorAll<HTMLElement>(FOCUSABLE)];
  if (items.length === 0) {
    event.preventDefault();
    return;
  }
  const first = items[0];
  const last = items[items.length - 1];
  const active = document.activeElement;
  if (event.shiftKey && (active === first || active === event.currentTarget)) {
    event.preventDefault();
    last.focus();
  } else if (!event.shiftKey && active === last) {
    event.preventDefault();
    first.focus();
  }
}

export function Dialog({ open, onClose, title, description, children, footer, size }: DialogProps) {
  // useRef: 그려진 DOM 요소를 가리키는 상자입니다. (panel.current가 대화상자 div)
  const panel = useRef<HTMLDivElement>(null);
  const titleId = useId();
  const descriptionId = useId();

  // 열릴 때 초점을 대화상자로 옮기고, 닫힐 때(정리 함수) 열기 전 자리로 돌려놓습니다.
  // (deps [open]: 열고 닫을 때마다 다시 돕니다)
  useEffect(() => {
    if (!open) return;
    const previous = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    panel.current?.focus();
    return () => previous?.focus();
  }, [open]);

  if (!open) return null;

  function onKeyDown(event: KeyboardEvent<HTMLDivElement>) {
    if (event.key === "Escape") {
      event.stopPropagation();
      onClose();
    } else if (event.key === "Tab") {
      trapFocus(event);
    }
  }

  return createPortal(
    <div
      className="fixed inset-0 z-50 flex items-center justify-center bg-black/45 p-4"
      onMouseDown={(event) => {
        // 대화상자 바깥(어두운 바탕)을 눌렀을 때만 닫습니다.
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div
        ref={panel}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        aria-describedby={description ? descriptionId : undefined}
        tabIndex={-1}
        onKeyDown={onKeyDown}
        className={dialogVariants({ size })}
      >
        <h2 id={titleId} className="text-base font-semibold">
          {title}
        </h2>
        {description && (
          <p id={descriptionId} className="mt-1.5 text-[13px] text-muted-foreground">
            {description}
          </p>
        )}
        {children && <div className="mt-4">{children}</div>}
        {footer && <div className="mt-5 flex flex-wrap justify-end gap-2">{footer}</div>}
      </div>
    </div>,
    document.body,
  );
}
