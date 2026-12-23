import { EmptyState, NO_REPORTS_MESSAGE } from "../components/EmptyState";
import { PageHeader } from "../components/PageHeader";
import { Badge } from "../components/ui/badge";
import { Banner } from "../components/ui/banner";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "../components/ui/table";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "../components/ui/tabs";
import {
  actionableCount,
  groupFindingsByProject,
  highestSeverity,
  menuBadgeFindings,
  projectKey,
  severityLabel,
} from "../lib/findings";
import { cn } from "../lib/cn";
import { CONTAINER, deployedLabel } from "../lib/devices";
import {
  frameworkLabel,
  missingVersionLookups,
  NONE,
  readLine,
  runtimeLabel,
  scopeTabs,
  securityStatus,
  SKIP_REASON_LABEL,
  UPGRADE_LABEL,
  uncheckedCount,
  type ScopeTab,
  type SecurityStatus,
} from "../lib/projects";
import { hasLoadError } from "../lib/reports";
import { MAYBE_NOT_FOUND, serviceLine, type ServiceLine } from "../lib/serviceLine";
import { useState } from "react";
import type {
  Finding,
  ProjectSummary,
  ProjectView,
  ReportsResponse,
  UpgradeVerdict,
} from "../types";
import { ProjectDetail } from "./ProjectDetail";
import { DIMMED, DOT_COLOR } from "./programParts";

export const PROJECTS_INFO = {
  title: "프로젝트 관리",
  description: "개인과 회사로 나눠 봅니다. 회사 탭은 색과 표시로 구분됩니다.",
};

const PERSONAL_STRIP = "개인 프로젝트 · 결과는 이 맥에 저장됩니다.";
const COMPANY_STRIP = "🔒 회사 프로젝트 · 이 맥에서만 보입니다.";
const NOTHING_CHECKABLE = "등록한 프로젝트 가운데 이 장비에서 점검할 수 있는 것이 없습니다";

// 등록한 뒤 아직 점검하지 않은 프로젝트를 알리는 글입니다. 줄이 하나도 없을 때는 점검하라는 말을 붙입니다.
function notCheckedYet(n: number): string {
  return `등록한 프로젝트 ${n}개를 아직 점검하지 않았습니다`;
}

// 프로젝트 관리 화면: 구분 탭(개인·회사) → 띠 → 표. 행을 누르면 상세가 열립니다.
export function ProjectsPage({
  reports,
  error,
  now,
  registered,
}: {
  reports: ReportsResponse | null;
  // 불러오기 오류 문구. 보고서 없이 오류만 있으면 오류 띠(위쪽)만 보이게 이 화면은 비워 둡니다.
  error: string | null;
  now: Date;
  // 설정에 등록한 프로젝트입니다. (설정을 못 읽었으면 null이고, 등록한 것이 없는 것으로 봅니다)
  // 보고서에 줄이 없는 것이 "등록한 것이 없음"인지 "아직 점검하지 않음"인지 가르는 데 씁니다.
  registered: ProjectView[] | null;
}) {
  // 고른 탭과 연 프로젝트는 "열쇠"만 상태로 들고, 값은 매번 보고서에서 다시 찾습니다.
  // 그래서 점검 뒤 보고서가 새로 와도 화면이 최신 값을 보입니다.
  const [selectedKey, setSelectedKey] = useState<string | null>(null);
  const [openName, setOpenName] = useState<string | null>(null);

  // 불러오기에 실패했으면 위쪽 오류 띠만 보이고, 이 화면은 비워 둡니다.
  if (hasLoadError({ reports, error })) return null;
  const noReports = !reports?.personal && !reports?.local;

  const header = <PageHeader title={PROJECTS_INFO.title} description={PROJECTS_INFO.description} />;
  if (noReports) {
    return (
      <section>
        {header}
        <EmptyState>{NO_REPORTS_MESSAGE}</EmptyState>
      </section>
    );
  }

  const tabs = scopeTabs(reports);
  // 점검할 수 있는데 보고서에 줄이 없는 프로젝트의 수입니다. 점검을 저절로 부르지는 않고 알리기만 합니다.
  const unchecked = uncheckedCount(registered ?? [], tabs);
  if (tabs.length === 0 && registered && registered.length > 0) {
    return (
      <section>
        {header}
        <EmptyState>
          {unchecked > 0
            ? `${notCheckedYet(unchecked)}. 위의 "지금 점검"을 누르세요`
            : NOTHING_CHECKABLE}
        </EmptyState>
      </section>
    );
  }
  if (tabs.length === 0) {
    return (
      <section>
        {header}
        <EmptyState>
          등록한 프로젝트가 없습니다.{" "}
          <a
            href="#settings"
            className="text-accent underline focus-visible:outline-2 focus-visible:outline-accent"
          >
            등록 화면
          </a>
          에서 프로젝트를 더하세요
        </EmptyState>
      </section>
    );
  }

  // 고른 탭이 없어졌으면(보고서가 바뀜) 첫 탭으로 돌아갑니다.
  const active = tabs.find((t) => t.key === selectedKey) ?? tabs[0];
  const buckets = groupFindingsByProject(active.report.findings);
  const opened = active.projects.find((p) => p.name === openName) ?? null;
  const openedFindings = opened ? (buckets.get(projectKey(opened.name))?.findings ?? []) : [];

  return (
    <section>
      {header}
      {unchecked > 0 && (
        <Banner tone="info" className="mb-3">
          {notCheckedYet(unchecked)}
        </Banner>
      )}
      <Tabs value={active.key} onValueChange={setSelectedKey}>
        <TabsList>
          {tabs.map((tab) => (
            <ScopeTabTrigger key={tab.key} tab={tab} />
          ))}
        </TabsList>
        <TabsContent value={active.key} className="space-y-3">
          {active.scope === "company" ? (
            <Banner tone="company">{COMPANY_STRIP}</Banner>
          ) : (
            <Banner tone="neutral">{PERSONAL_STRIP}</Banner>
          )}
          <ProjectTable
            tab={active}
            reports={reports}
            deployedOf={(p) => registered?.find((r) => r.name === p.name)?.deployed}
            now={now}
            findingsOf={(p) => buckets.get(projectKey(p.name))?.findings ?? []}
            onOpen={setOpenName}
          />
        </TabsContent>
      </Tabs>
      <ProjectDetail
        project={opened}
        findings={openedFindings}
        now={now}
        onClose={() => setOpenName(null)}
      />
    </section>
  );
}

// 탭 하나: 개인/회사 + 조치 필요 개수(있을 때만). 회사 탭은 보라색과 🔒입니다.
function ScopeTabTrigger({ tab }: { tab: ScopeTab }) {
  const count = actionableCount(tab.report.findings, "project");
  const highest = highestSeverity(menuBadgeFindings(tab.report.findings, "project"));
  const company = tab.scope === "company";
  return (
    <TabsTrigger value={tab.key} tone={company ? "company" : "default"}>
      {company && <span aria-hidden="true">🔒 </span>}
      {company ? "회사" : "개인"}
      {count > 0 && highest && (
        <Badge variant={highest}>
          <span aria-hidden="true">{count}</span>
          <span className="sr-only">조치 필요 {count}건</span>
        </Badge>
      )}
    </TabsTrigger>
  );
}

function ProjectTable({
  tab,
  reports,
  deployedOf,
  now,
  findingsOf,
  onOpen,
}: {
  tab: ScopeTab;
  // 둘째 줄을 셀 보고서 한 쌍입니다. 둘째 줄은 늘 개인 보고서의 장비 구역에서 읽습니다.
  reports: ReportsResponse | null;
  // 등록 정보에 적힌, 그 프로젝트가 떠 있는 곳의 날 값입니다("container"나 서버 이름). 적혀 있지 않으면 undefined입니다.
  deployedOf: (project: ProjectSummary) => string | undefined;
  // 이름 아래의 글에서 마지막 커밋과 받아 둔 때가 얼마나 지났는지 셀 지금 시각입니다.
  now: Date;
  findingsOf: (project: ProjectSummary) => Finding[];
  onOpen: (name: string) => void;
}) {
  return (
    <Table>
      <TableHeader>
        <TableRow>
          <TableHead>프로젝트</TableHead>
          <TableHead>스택</TableHead>
          <TableHead>런타임</TableHead>
          <TableHead>업그레이드</TableHead>
          <TableHead>보안</TableHead>
          <TableHead>서비스</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {tab.projects.map((project) => {
          const findings = findingsOf(project);
          // 둘째 줄은 개인 탭이고 떠 있는 곳이 서버 이름일 때만입니다.
          const deployed = deployedOf(project);
          const line =
            tab.scope === "personal" && deployed !== undefined && deployed !== CONTAINER
              ? serviceLine(reports?.personal ?? null, deployed, project.name, now)
              : null;
          return (
            // 행 어디를 눌러도 열립니다. 키보드는 첫 칸의 단추로 열고, 그 클릭이 행까지 올라가 같은 일을 합니다.
            // 프로젝트 이름은 모든 프로젝트에서 하나뿐이라 열쇠로 씁니다.
            <TableRow
              key={project.name}
              onClick={() => onOpen(project.name)}
              className="cursor-pointer hover:bg-muted/60"
            >
              <TableCell>
                {/* truncate: 긴 이름은 …으로 줄이고, 전체 이름은 title(마우스를 올리면 보임)로 알려 줍니다. */}
                <button
                  type="button"
                  title={project.name}
                  className="block max-w-[14rem] truncate text-left font-medium focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-accent"
                >
                  {project.name}
                </button>
                <ReadLineText project={project} now={now} />
              </TableCell>
              {project.skipped ? (
                // 읽지 않은 프로젝트라 업그레이드·보안 판정을 보이지 않습니다. (서버는 빈 판정을 적어 둡니다)
                <TableCell colSpan={4} className="text-muted-foreground">
                  {SKIP_REASON_LABEL[project.skipped]}
                </TableCell>
              ) : (
                <>
                  <TableCell>{frameworkLabel(project)}</TableCell>
                  <TableCell>{runtimeLabel(project)}</TableCell>
                  <TableCell>
                    <UpgradeCell
                      verdict={project.verdict.upgrade}
                      missing={missingVersionLookups(project)}
                    />
                  </TableCell>
                  <TableCell>
                    <SecurityCell status={securityStatus(findings, project)} />
                  </TableCell>
                </>
              )}
              {/* 떠 있는 곳은 이 맥의 점검과 상관없이 등록 정보에 있으므로 건너뛴 줄에도 서비스 칸을 그립니다. */}
              <TableCell>
                <ServiceCell deployed={deployed} line={line} />
              </TableCell>
            </TableRow>
          );
        })}
      </TableBody>
    </Table>
  );
}

// 프로젝트 이름 아래의 작은 글: 점검이 무엇을 읽었는지(기준 가지인지 폴더인지)를 말합니다.
// 받아 둔 지 오래됐으면 그 말이 " · " 뒤에 경고 색으로 붙습니다. 점검하지 못한 줄에는 없습니다.
function ReadLineText({ project, now }: { project: ProjectSummary; now: Date }) {
  const line = readLine(project, now);
  if (!line) return null;
  return (
    <div className="mt-0.5 text-[11px] text-muted-foreground">
      <span title={line.advice ?? undefined}>{line.text}</span>
      {line.stale && (
        <>
          {" · "}
          <span className="text-sev-medium">{line.stale}</span>
        </>
      )}
    </div>
  );
}

const UPGRADE_VARIANT = {
  eol: "urgent",
  "new-version": "medium",
  patch: "low",
  latest: "ok",
  unverified: "neutral",
  none: "neutral",
} as const satisfies Record<UpgradeVerdict, "urgent" | "medium" | "low" | "ok" | "neutral">;

// verdict: Rust가 정한 업그레이드 판정. missing: 하지 못한 버전 조회의 출처 이름들.
// "확인 못 함"일 때 title(마우스를 올리면 보임)로 이유를 알려 줍니다.
function UpgradeCell({ verdict, missing }: { verdict: UpgradeVerdict; missing: string[] }) {
  const title =
    verdict === "unverified"
      ? `버전 조회(${missing.join("·")})를 하지 못해 최신인지 확인하지 못했습니다`
      : undefined;
  return (
    <Badge variant={UPGRADE_VARIANT[verdict]} title={title}>
      {UPGRADE_LABEL[verdict]}
    </Badge>
  );
}

function SecurityCell({ status }: { status: SecurityStatus }) {
  return (
    <span className="inline-flex items-center gap-2">
      {status.kind === "found" && (
        <Badge variant={status.highest}>
          {severityLabel(status.highest)} · {status.count}건
        </Badge>
      )}
      {status.kind === "none" && <span className="text-ok">없음</span>}
      {status.kind === "unverified" && (
        <Badge variant="neutral" title="취약점 조회(osv)를 하지 못해 확인하지 못했습니다">
          확인 못 함
        </Badge>
      )}
      {status.kind === "unjudged" && <span>{NONE}</span>}
      {status.unverifiable !== null && (
        <span className="text-[11px] text-muted-foreground">
          비공개 {status.unverifiable}개 확인 불가
        </span>
      )}
    </span>
  );
}

// 서비스 열: 떠 있는 곳의 이름표와, 개인 탭의 서버 이름이면 그 아래 그 서버에서 읽은 한 줄입니다. 적혀 있지 않으면 —입니다.
function ServiceCell({
  deployed,
  line,
}: {
  // 등록 정보에 적힌 떠 있는 곳의 날 값입니다. 적혀 있지 않으면 undefined입니다.
  deployed: string | undefined;
  // 그 서버에서 읽은 둘째 줄입니다. 개인 탭의 서버 이름이 아니면 null입니다.
  line: ServiceLine | null;
}) {
  // 빈 글도 적혀 있지 않은 것으로 봅니다(지금까지와 같게).
  const label = deployedLabel(deployed);
  if (!label) return <span>{NONE}</span>;
  return (
    <>
      <span className="font-medium">{label}</span>
      {line && <ServiceLineText line={line} />}
    </>
  );
}

// 서비스 칸의 둘째 줄입니다. 배지를 쓰지 않고 글 색과 점으로만 알립니다.
function ServiceLineText({
  line,
}: {
  // serviceLine이 센 둘째 줄입니다. 넣는 글은 이 값의 글과 수뿐입니다.
  line: ServiceLine;
}) {
  return (
    <div
      className={cn("mt-0.5 text-[11px] text-muted-foreground", line.dimmed && DIMMED)}
      title={line.title ?? undefined}
    >
      <span
        className={line.headTone !== null ? DOT_COLOR[line.headTone] : undefined}
        title={line.headTone !== null ? line.findingTitle : undefined}
      >
        {line.head}
      </span>
      {line.containers && (
        <>
          {" · "}
          <span title={line.containers.flagged ? line.findingTitle : undefined}>
            <span aria-hidden="true" className={DOT_COLOR[line.containers.dot]}>
              ●
            </span>{" "}
            {line.containers.text}
          </span>
        </>
      )}
      {line.staleRow && (
        <>
          {" · "}
          {MAYBE_NOT_FOUND}
        </>
      )}
    </div>
  );
}
