import type { Scope } from "../types";
import { Badge } from "./ui/badge";

// 범위 배지: 개인은 강조색, 회사는 보라 테두리와 🔒입니다.
export function ScopeBadge({ scope }: { scope: Scope }) {
  if (scope === "company") {
    return (
      <Badge variant="company">
        <span aria-hidden="true">🔒</span>회사
      </Badge>
    );
  }
  return <Badge variant="accent">개인</Badge>;
}
