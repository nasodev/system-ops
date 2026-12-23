import { cloneElement, useId, type ReactElement, type ReactNode } from "react";
import { cn } from "../lib/cn";

// 양식 칸 하나: 이름표 + 입력 + (있으면) 입력 옆 단추 + (있으면) 빨간 오류 문구 + (있으면) 회색 도움말.
// <label> 안에 입력을 넣으면 이름표를 누르거나 이름으로 찾을 때 그 입력과 이어집니다.
// 오류 문구는 이름표 밖에 둡니다. 이름표의 이름이 오류 때문에 바뀌지 않게 하려는 것입니다.
// 오류가 있으면 입력에 aria-invalid와 aria-describedby(오류 문구의 id)를 붙여, 화면 읽기 프로그램이 문구를 읽게 합니다.
// 도움말(hint)도 이름표 밖에 두고 aria-describedby로 이어, 칸의 이름은 그대로 두고 화면 읽기 프로그램이 함께 읽게 합니다. (오류 글이 있으면 오류 글 다음입니다)
export function Field({
  label,
  error,
  hint,
  className,
  action,
  children,
}: {
  label: string;
  error?: string;
  // 칸 아래의 회색 도움말입니다. 이름표 밖에 그리고, 오류 글 id 다음에 aria-describedby로 잇습니다.
  hint?: string;
  className?: string;
  // 입력 옆에 두는 단추입니다. 오류 문구처럼 이름표 밖에 그려, 입력의 이름이 단추 글로 바뀌지 않게 합니다.
  action?: ReactNode;
  // 입력 하나(Input·Select). cloneElement로 속성을 더해 넣기 위해 요소 하나여야 합니다.
  children: ReactElement<{ "aria-invalid"?: boolean; "aria-describedby"?: string }>;
}) {
  // useId: 화면에서 겹치지 않는 id를 만들어 줍니다. (칸마다 하나씩)
  const errorId = useId();
  const hintId = useId();
  const describedBy = [error ? errorId : null, hint ? hintId : null]
    .filter((id) => id !== null)
    .join(" ");
  // cloneElement: 받은 입력 요소를 복사하면서 속성을 더합니다.
  const control =
    describedBy === ""
      ? children
      : cloneElement(
          children,
          error
            ? { "aria-invalid": true, "aria-describedby": describedBy }
            : { "aria-describedby": describedBy },
        );
  const labelled = (
    <label className={cn("flex min-w-0 flex-col gap-1 text-[13px]", action && "flex-1")}>
      <span className="font-medium">{label}</span>
      {control}
    </label>
  );
  return (
    <div className={cn("flex min-w-0 flex-col gap-1", className)}>
      {/* 단추가 있으면 입력과 한 줄에 놓습니다. (items-end: 단추를 입력 높이에 맞춥니다) */}
      {action ? (
        <div className="flex min-w-0 items-end gap-2">
          {labelled}
          {action}
        </div>
      ) : (
        labelled
      )}
      {error && (
        <p id={errorId} className="text-xs text-sev-urgent">
          {error}
        </p>
      )}
      {hint && (
        <p id={hintId} className="text-xs text-muted-foreground">
          {hint}
        </p>
      )}
    </div>
  );
}
