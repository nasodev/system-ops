import { Button } from "../components/ui/button";
import { Spinner } from "../components/ui/spinner";
import { timeAgo } from "../lib/findings";
import { allLookups, lastCheckedAt } from "../lib/reports";
import type { ReportsResponse } from "../types";
import { LookupSummary } from "./LookupSummary";

// 위쪽 줄: 마지막 점검 시각(개인·회사), 조회 상태 요약, 지금 점검 단추
// 마지막 점검은 그 범위의 프로젝트를 점검한 시각입니다. (장비·플러그인만 새로 써서 파일이 바뀐 것은 점검으로 치지 않습니다)
export function TopBar({
  reports,
  now,
  checking,
  onCheck,
  blocked,
}: {
  reports: ReportsResponse | null;
  now: Date;
  checking: boolean;
  onCheck: () => void;
  // 있으면 지금 점검을 끄고 그 글을 title로 둡니다. 돌림 표시는 점검 중에만 붙습니다.
  blocked?: string;
}) {
  // 조회 기록은 범위마다 나뉘어 있어 두 보고서의 것을 합쳐 보입니다.
  const lookups = allLookups(reports);
  // min-w-0 flex-1: 왼쪽 정보 칸이 남은 폭만 쓰고 그보다 좁아질 수 있어, 긴 조회 줄은 칸 안에서 줄바꿈합니다.
  return (
    <header className="flex min-w-0 flex-wrap items-center justify-between gap-x-4 gap-y-2 border-b border-border bg-surface px-4 py-3 sm:px-5">
      <div className="min-w-0 flex-1 space-y-1">
        <p className="flex flex-wrap items-center gap-x-2 gap-y-0.5 text-[13px]">
          <LastCheck label="개인 마지막 점검" at={lastCheckedAt(reports?.personal)} now={now} />
          {/* 좁은 화면에서는 두 시각이 두 줄로 나뉘므로 가운뎃점을 숨깁니다. (줄 끝에 홀로 남지 않게) */}
          <span aria-hidden="true" className="hidden text-muted-foreground sm:inline">
            ·
          </span>
          <LastCheck
            label="회사 마지막 점검"
            at={lastCheckedAt(reports?.local)}
            now={now}
            company
          />
        </p>
        {lookups.length > 0 && <LookupSummary lookups={lookups} now={now} />}
      </div>
      <Button
        variant="primary"
        onClick={onCheck}
        disabled={checking || blocked !== undefined}
        title={blocked}
        aria-busy={checking}
      >
        {checking && <Spinner />}
        지금 점검
      </Button>
    </header>
  );
}

function LastCheck({
  label,
  at,
  now,
  company = false,
}: {
  label: string;
  at: string | null;
  now: Date;
  company?: boolean;
}) {
  return (
    <span className="inline-flex items-center gap-1.5 whitespace-nowrap">
      {company && (
        <span aria-hidden="true" className="text-company">
          🔒
        </span>
      )}
      <span className="text-muted-foreground">{label}</span>
      {at ? (
        // title: 마우스를 올리면 정확한 시각이 보입니다.
        <time dateTime={at} title={new Date(at).toLocaleString("ko-KR")} className="font-medium">
          {timeAgo(at, now)}
        </time>
      ) : (
        <span className="font-medium">없음</span>
      )}
    </span>
  );
}
