import { Badge, type badgeVariants } from "../components/ui/badge";
import { timeAgo } from "../lib/findings";
import { lookupState, type LookupState } from "../lib/reports";
import type { LookupStatus } from "../types";
import type { VariantProps } from "class-variance-authority";

type BadgeVariant = NonNullable<VariantProps<typeof badgeVariants>["variant"]>;

const STATE_VARIANT: Record<LookupState, BadgeVariant> = {
  ok: "ok",
  캐시: "neutral",
  오프라인: "low",
  실패: "urgent",
};

// 배지 글입니다. 캐시는 그 값을 언제 받았는지 함께 씁니다. (예: 캐시 3일 전)
function badgeText(lookup: LookupStatus, state: LookupState, now: Date): string {
  return state === "캐시" ? `캐시 ${timeAgo(lookup.at, now)}` : state;
}

// 마우스를 올리면 보이는 글: 마지막 조회 시각(이 맥의 시간대), 오류가 있으면 그 아래 줄에 오류 문구
function pairTitle(lookup: LookupStatus): string {
  const when = `마지막 조회 ${new Date(lookup.at).toLocaleString("ko-KR")}`;
  return lookup.error ? `${when}\n${lookup.error}` : when;
}

// 공개 정보 조회(osv·endoflife …) 출처마다 상태를 한 줄로 보여 줍니다. 터미널의 `조회:` 줄과 같습니다.
// 마우스를 올리면 출처마다 마지막 조회 시각이, 실패한 출처는 오류 문구도 보입니다.
export function LookupSummary({ lookups, now }: { lookups: readonly LookupStatus[]; now: Date }) {
  return (
    // flex-wrap: 폭이 모자라면 쌍 단위로 다음 줄로 넘어갑니다. 한 쌍(출처 이름 + 배지)은 whitespace-nowrap으로 끊지 않습니다.
    <p className="flex min-w-0 flex-wrap items-center gap-x-2.5 gap-y-1 text-xs text-muted-foreground">
      <span>조회</span>
      {lookups.map((lookup) => {
        const state = lookupState(lookup);
        return (
          <span
            key={lookup.source}
            className="inline-flex shrink-0 items-center gap-1 whitespace-nowrap"
            title={pairTitle(lookup)}
          >
            <span className="font-mono">{lookup.source}</span>
            <Badge variant={STATE_VARIANT[state]}>{badgeText(lookup, state, now)}</Badge>
          </span>
        );
      })}
    </p>
  );
}
