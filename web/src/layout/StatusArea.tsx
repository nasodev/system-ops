import { Banner } from "../components/ui/banner";
import { Spinner } from "../components/ui/spinner";

// 본문 맨 위의 알림 자리입니다: 오류(빨강) → 안내(점검 기다림) → 보고서 읽기 오류(호박) → 마지막 점검의 경고
export function StatusArea({
  error,
  notice,
  reportErrors,
  warnings,
  onDismissError,
}: {
  error: string | null;
  notice: string | null;
  reportErrors: readonly string[];
  warnings: readonly string[];
  onDismissError: () => void;
}) {
  if (!error && !notice && reportErrors.length === 0 && warnings.length === 0) return null;
  return (
    <div className="mb-4 flex flex-col gap-2">
      {/* 멈춘 설정의 글은 들여 쓴 명령 줄이 있는 여러 줄이라, 줄바꿈과 앞 공백을 살립니다. */}
      {error && (
        <Banner tone="error" onDismiss={onDismissError} className="whitespace-pre-wrap">
          {error}
        </Banner>
      )}
      {notice && (
        <Banner tone="info" icon={<Spinner className="text-accent" />}>
          {notice}
        </Banner>
      )}
      {reportErrors.map((text) => (
        <Banner key={text} tone="warning">
          {text}
        </Banner>
      ))}
      {warnings.length > 0 && <WarningsPanel warnings={warnings} />}
    </div>
  );
}

// <details>: 눌러서 펴고 접는 브라우저 기본 상자라 따로 상태를 들지 않습니다. 처음에는 접혀 있습니다.
function WarningsPanel({ warnings }: { warnings: readonly string[] }) {
  return (
    <details className="rounded-lg border border-sev-medium/40 bg-sev-medium/8 px-3 py-2 text-[13px]">
      <summary className="cursor-pointer font-medium text-sev-medium">
        경고 {warnings.length}건
      </summary>
      <ul className="mt-2 list-disc space-y-1 pl-5 break-words">
        {warnings.map((warning, index) => (
          // key: 같은 글의 경고가 둘일 수 있어 순서 번호를 씁니다. (목록은 점검마다 통째로 바뀝니다)
          <li key={index}>{warning}</li>
        ))}
      </ul>
    </details>
  );
}
