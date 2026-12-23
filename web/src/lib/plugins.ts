// 플러그인 관리 화면의 이름표와 계산입니다.
import type {
  Finding,
  ItemKind,
  ItemView,
  PluginStatus,
  ReportsResponse,
  UpstreamState,
} from "../types";
import { ITEM_KIND_LABEL } from "./items";

// 항목 종류(kind)의 화면 이름입니다. 등록 화면과 같은 이름표(ITEM_KIND_LABEL)를 씁니다.
export function kindLabel(kind: ItemKind): string {
  return ITEM_KIND_LABEL[kind];
}

// 원본(upstream) 칸의 이름입니다.
export const UPSTREAM_LABEL: Record<UpstreamState, string> = {
  "up-to-date": "최신",
  behind: "뒤처짐",
  ahead: "안 올린 커밋",
  diverged: "갈라짐",
  unknown: "알 수 없음",
  "not-checked": "확인 안 함",
};

export type StateTone = "ok" | "low" | "medium" | "neutral";

// 배지 색: 최신은 초록, 뒤처짐은 낮음, 안 올린 커밋·갈라짐은 보통, 나머지는 회색입니다.
export function upstreamTone(state: UpstreamState): StateTone {
  switch (state) {
    case "up-to-date":
      return "ok";
    case "behind":
      return "low";
    case "ahead":
    case "diverged":
      return "medium";
    default:
      return "neutral";
  }
}

// 설치 칸: 버전이 있으면 버전, 없으면 커밋 앞 7자리, 둘 다 없으면 null입니다.
export function installedLabel(plugin: PluginStatus): string | null {
  return plugin.version ?? plugin.head?.slice(0, 7) ?? null;
}

// 이 줄의 plugin.* finding입니다. finding의 host가 그 줄의 장비이고, project가 그 줄의 가리킴(`<종류>/<이름>`)입니다.
// 종류까지 견주므로 이름이 같은 도구와 마켓플레이스의 결과가 서로의 줄에 붙지 않고, 장비까지 견주므로 다른 장비에 있는
// 같은 항목의 결과도 붙지 않습니다. 이름에 `/`가 들 수 있어 결과 이름은 쪼개 읽지 않습니다.
export function pluginFindings(findings: readonly Finding[], plugin: PluginStatus): Finding[] {
  const item = `${plugin.kind}/${plugin.name}`;
  return findings.filter(
    (f) => f.id.startsWith("plugin.") && f.host === plugin.device && f.project === item,
  );
}

// 등록한 항목 가운데 그 항목의 구분인 보고서(개인은 개인 보고서, 회사는 회사 보고서)에 줄이 없는 것입니다.
// 등록한 뒤 아직 점검하지 않은 항목입니다. 장비, 종류, 이름이 모두 같아야 그 항목의 줄입니다.
// 줄이 다른 구분의 보고서에만 있으면(설정에서 구분을 손으로 고친 뒤 아직 점검하지 않음) 점검하지 않은 것으로 봅니다.
// 구분이 없는 항목은 서버처럼 회사로 봅니다.
export function uncheckedItems(items: readonly ItemView[], reports: ReportsResponse): ItemView[] {
  return items.filter((item) => {
    const report = (item.scope ?? "company") === "personal" ? reports.personal : reports.local;
    const rows = report?.plugins ?? [];
    return !rows.some(
      (row) => row.device === item.device && row.kind === item.kind && row.name === item.name,
    );
  });
}
