import { EmptyState, NO_REPORTS_MESSAGE } from "../components/EmptyState";
import { PageHeader } from "../components/PageHeader";
import { Badge } from "../components/ui/badge";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "../components/ui/table";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "../components/ui/tabs";
import { PENDING_DEVICE_NOTE, REGISTER_FOR_TABS_NOTE, pluginTabs } from "../lib/devices";
import {
  installedLabel,
  kindLabel,
  pluginFindings,
  uncheckedItems,
  upstreamTone,
  UPSTREAM_LABEL,
} from "../lib/plugins";
import { hasLoadError } from "../lib/reports";
import { cn } from "../lib/cn";
import { useState } from "react";
import type {
  ConfigResponse,
  DeviceView,
  ItemView,
  Report,
  ReportsResponse,
  Scope,
} from "../types";

export const PLUGINS_INFO = { title: "플러그인 관리" };

// 점검은 등록한 항목만 보므로, 구역이 비었으면 그 구분으로 등록한 항목이 없는 것입니다.
const NO_ITEMS_MESSAGE = "등록한 항목이 없습니다";
// 구역이 비었는데 그 구분으로 등록한 항목이 있으면, 등록한 뒤 아직 점검하지 않은 것입니다.
const SECTION_NOT_CHECKED = "아직 점검하지 않았습니다";
// 구역이 비었는데 그 구분으로 등록한 항목이 모두 Claude 점검을 꺼 둬서 점검하지 않는 것일 때의 글입니다.
const SECTION_NOTHING_CHECKED = "점검하는 항목이 없습니다";
// 두 구역이 모두 비었을 때 구역 위에 등록 화면으로 가는 길과 함께 보이는 글입니다.
const ITEMS_ONLY_NOTE = "도구, Claude 플러그인, 마켓플레이스, 스킬은 등록한 것만 점검합니다.";
const NONE = "—";

// 항목을 등록한 뒤 아직 점검하지 않았을 때 두 구역 위에 보이는 글입니다. 등록해도 점검은 저절로 돌지 않습니다.
function uncheckedMessage(count: number): string {
  return `등록한 항목 ${count}개를 아직 점검하지 않았습니다. 위의 "지금 점검"을 누르세요`;
}

// Claude 점검을 꺼 둬서(`[claude] enabled = false`) 줄이 생기지 않는 Claude 항목이 있을 때 두 구역 위에 보이는 글입니다.
function claudeOffMessage(count: number): string {
  return `Claude 점검이 꺼져 있어 Claude 플러그인·마켓플레이스 ${count}개는 점검하지 않습니다`;
}

// Claude 점검을 끄면 줄이 생기지 않는 종류입니다. (도구와 스킬은 상관없습니다)
function isClaudeKind(item: ItemView): boolean {
  return item.kind === "claude-plugin" || item.kind === "marketplace";
}

// 플러그인 관리 화면: 이 장비가 등록돼 있고 개인 보고서나 회사 보고서가 있으면 장비 탭(이 장비 / 다른 개발 PC) → 내용입니다.
// 이 장비를 등록하지 않았으면 탭도 줄도 없이 등록을 권하는 한 줄과 등록 화면으로 가는 길만 보입니다.
// 등록했지만 개인 보고서도 회사 보고서도 아직 없으면 탭 없이 점검하라는 안내만 보입니다.
export function PluginsPage({
  reports,
  config,
  error,
}: {
  reports: ReportsResponse | null;
  // 설정을 불러오지 못했으면 null입니다. 그때는 이 화면을 비워 둡니다.
  config: ConfigResponse | null;
  // 불러오기 오류 문구. 보고서 없이 오류만 있으면 오류 띠(위쪽)만 보이게 이 화면은 비워 둡니다.
  error: string | null;
}) {
  // 고른 탭의 id입니다. 그 탭이 없어졌으면(장비를 지움) 첫 탭으로 돌아갑니다.
  const [chosen, setChosen] = useState<string | null>(null);
  if (hasLoadError({ reports, error })) return null;
  // 설정을 모르면 이 장비와 탭이 틀리므로 위쪽 오류 글만 보이게 비워 둡니다.
  if (config === null) return null;

  const header = <PageHeader title={PLUGINS_INFO.title} />;
  // 이 장비를 등록하지 않았는지를 보고서보다 먼저 봅니다. 그동안은 점검한 뒤에도 이 화면에 탭도 줄도 보이지 않으므로, 보고서가 없을 때도 점검하라는 글 대신 등록 안내를 보입니다.
  const tabs = pluginTabs(config);
  if (tabs === null) {
    return (
      <section className="space-y-4">
        {header}
        <p className="text-[13px] text-muted-foreground">
          {REGISTER_FOR_TABS_NOTE} <RegisterLink />
        </p>
      </section>
    );
  }
  if (!reports?.personal && !reports?.local) {
    return (
      <section>
        {header}
        <EmptyState>{NO_REPORTS_MESSAGE}</EmptyState>
      </section>
    );
  }

  const items = config.items;
  const claudeEnabled = config.claudeEnabled;
  const current = tabs.find((tab) => tab.id === chosen) ?? tabs[0];
  return (
    <section>
      {header}
      <Tabs value={current.id} onValueChange={setChosen}>
        <TabsList>
          {tabs.map((tab) => (
            <TabsTrigger key={tab.id} value={tab.id}>
              {tab.label}
            </TabsTrigger>
          ))}
        </TabsList>
        {tabs.map((tab) => (
          <TabsContent key={tab.id} value={tab.id}>
            {tab.view === "this" && tab.device && (
              <PluginContent
                reports={reports}
                items={items}
                device={tab.device}
                claudeEnabled={claudeEnabled}
              />
            )}
            {tab.view === "pending" && <EmptyState>{PENDING_DEVICE_NOTE}</EmptyState>}
          </TabsContent>
        ))}
      </Tabs>
    </section>
  );
}

// 설정 화면(등록 화면)으로 가는 링크입니다.
function RegisterLink() {
  return (
    <a
      href="#settings"
      className="text-accent underline focus-visible:outline-2 focus-visible:outline-accent"
    >
      등록 화면으로
    </a>
  );
}

// 이 장비의 내용: 개인 구역 → 회사 구역. 보고서가 하나는 있을 때만 그립니다.
// items는 설정에 등록한 모든 장비의 항목이고, device는 그 탭의 장비(이 장비)입니다.
// - 이 장비에 등록한 항목(프로그램 말고) 가운데 그 항목의 구분인 보고서에 줄이 없는 것이 있으면 구역 위에 점검하라는 글을 보입니다.
//   Claude 점검이 꺼져 있으면(claudeEnabled가 false) Claude 플러그인·마켓플레이스는 세지 않고, 그 수를 따로 알립니다.
// - 이 장비에 아무것도 등록하지 않았고 줄도 없으면 구역 위에 등록 화면으로 가는 길을 보입니다.
// - 빈 구역의 글은 차례대로: 그 구분으로 등록한 항목 가운데 아직 점검하지 않은 것이 있으면 아직 점검하지 않았다,
//   그 구분으로 등록한 항목이 모두 Claude 점검을 꺼 둔 것이면 점검하는 항목이 없다, 그 밖에는 등록한 항목이 없다입니다.
function PluginContent({
  reports,
  items,
  device,
  claudeEnabled,
}: {
  reports: ReportsResponse;
  items: readonly ItemView[];
  device: DeviceView;
  claudeEnabled: boolean;
}) {
  // 이 장비의 항목만 셉니다. 다른 장비에 남은 도구, Claude 플러그인, 마켓플레이스, 스킬은 점검하지 않아 줄이 생기지 않습니다.
  const registered = items.filter((item) => item.kind !== "program" && item.device === device.name);
  // Claude 점검을 꺼 둬서 줄이 생기지 않는 항목은 아직 점검하지 않은 것으로 세지 않습니다.
  const skipped = claudeEnabled ? [] : registered.filter(isClaudeKind);
  const counted = registered.filter((item) => !skipped.includes(item));
  const unchecked = uncheckedItems(counted, reports);
  const noRows =
    (reports.personal?.plugins.length ?? 0) === 0 && (reports.local?.plugins.length ?? 0) === 0;
  const nothingRegistered = noRows && registered.length === 0;
  // 빈 구역의 글입니다.
  const emptyText = (scope: Scope) => {
    if (unchecked.some((item) => item.scope === scope)) return SECTION_NOT_CHECKED;
    const ofScope = registered.filter((item) => item.scope === scope);
    if (ofScope.length > 0 && ofScope.every((item) => skipped.includes(item))) {
      return SECTION_NOTHING_CHECKED;
    }
    return NO_ITEMS_MESSAGE;
  };
  return (
    <div className="space-y-4">
      {unchecked.length > 0 && (
        <p className="text-[13px] text-muted-foreground">{uncheckedMessage(unchecked.length)}</p>
      )}
      {skipped.length > 0 && (
        <p className="text-[13px] text-muted-foreground">{claudeOffMessage(skipped.length)}</p>
      )}
      {nothingRegistered && (
        <p className="text-[13px] text-muted-foreground">
          {ITEMS_ONLY_NOTE} <RegisterLink />
        </p>
      )}
      <PluginSection title="개인" report={reports.personal} emptyText={emptyText("personal")} />
      <PluginSection
        title="회사 🔒"
        report={reports.local}
        emptyText={emptyText("company")}
        company
      />
    </div>
  );
}

// 구역 하나: 제목 + 표. 회사 구역은 보라 테두리와 옅은 바탕으로 구분합니다. 줄이 없으면 emptyText를 보입니다.
function PluginSection({
  title,
  report,
  emptyText,
  company = false,
}: {
  title: string;
  report: Report | null;
  emptyText: string;
  company?: boolean;
}) {
  // aria-label로 구역 이름을 달아, 화면 읽기 프로그램과 시험이 구역을 이름으로 찾게 합니다.
  return (
    <section
      aria-label={title}
      className={cn(
        "space-y-3 rounded-lg border p-3",
        company ? "border-company/45 bg-company/8" : "border-border",
      )}
    >
      <h2 className={cn("text-sm font-semibold", company && "text-company")}>{title}</h2>
      {report === null ? (
        <EmptyState>{NO_REPORTS_MESSAGE}</EmptyState>
      ) : report.plugins.length === 0 ? (
        <EmptyState>{emptyText}</EmptyState>
      ) : (
        <PluginTable report={report} />
      )}
    </section>
  );
}

function PluginTable({ report }: { report: Report }) {
  return (
    <Table>
      <TableHeader>
        <TableRow>
          <TableHead>이름</TableHead>
          <TableHead>종류</TableHead>
          <TableHead>설치</TableHead>
          <TableHead>최신</TableHead>
          <TableHead>원본</TableHead>
          <TableHead>변경</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {report.plugins.map((plugin) => (
          <PluginRow
            key={`${plugin.device}/${plugin.kind}/${plugin.name}`}
            plugin={plugin}
            report={report}
          />
        ))}
      </TableBody>
    </Table>
  );
}

function PluginRow({ plugin, report }: { plugin: Report["plugins"][number]; report: Report }) {
  const findings = pluginFindings(report.findings, plugin);
  return (
    <TableRow>
      <TableCell>
        <div className="font-medium">{plugin.name}</div>
        {findings.length > 0 && (
          <div className="mt-1 flex flex-wrap gap-1">
            {findings.map((f) => (
              <Badge key={f.id} variant={f.severity} title={f.suggestion ?? undefined}>
                {f.title}
              </Badge>
            ))}
          </div>
        )}
      </TableCell>
      <TableCell>{kindLabel(plugin.kind)}</TableCell>
      <TableCell>{installedLabel(plugin) ?? NONE}</TableCell>
      <TableCell>{plugin.latest ?? NONE}</TableCell>
      <TableCell>
        {plugin.found ? (
          <Badge variant={upstreamTone(plugin.upstream)}>{UPSTREAM_LABEL[plugin.upstream]}</Badge>
        ) : (
          <span className="font-medium text-sev-urgent">찾을 수 없음</span>
        )}
      </TableCell>
      <TableCell>
        {plugin.dirty > 0 ? <Badge variant="low">{plugin.dirty}개</Badge> : NONE}
      </TableCell>
    </TableRow>
  );
}
