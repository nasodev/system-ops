import { severityLabel } from "../lib/findings";
import type { Severity } from "../types";
import { Badge } from "./ui/badge";

// 등급 배지: 긴급(빨강)·높음(주황)·보통(호박)·낮음(회청)
export function SeverityBadge({ severity }: { severity: Severity }) {
  return <Badge variant={severity}>{severityLabel(severity)}</Badge>;
}
