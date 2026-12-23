import { EmptyState, NO_REPORTS_MESSAGE } from "../components/EmptyState";
import { PageHeader } from "../components/PageHeader";
import { Badge } from "../components/ui/badge";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "../components/ui/tabs";
import { REGISTER_THIS_NOTE, companyAliasNote, noAliasNote, programTabs } from "../lib/devices";
import { hasLoadError } from "../lib/reports";
import type { UpdatesApi } from "../lib/update";
import {
  PARTIAL_LABEL,
  REACH_LABEL,
  deviceSectionOf,
  hasKeptProgramRows,
  programRows,
  tabMark,
  uncheckedProgramCount,
  updateLogLook,
  type ProgramRow,
} from "../lib/programs";
import { useState } from "react";
import type {
  ConfigResponse,
  DeviceSection,
  DeviceView,
  ItemView,
  ProjectView,
  ReportsResponse,
} from "../types";
import {
  DIMMED,
  LINE_CLASS,
  NOT_CHECKED_MESSAGE,
  NO_PROGRAMS_MESSAGE,
  NoteWithLink,
  ProgramTable,
  UpdateLogGroup,
  cutMessage,
  lastResultMessage,
  noProgramsOnMessage,
  notReadMessage,
  nothingReadMessage,
  pathFailedMessage,
  pathUnsupportedMessage,
  readMessage,
  sshHintOf,
  uncheckedMessage,
} from "./programParts";
import { ServerDeviceTab } from "./ServerDeviceTab";

export { DIMMED } from "./programParts";

export const PROGRAMS_INFO = {
  title: "프로그램 관리",
  description:
    "등록한 장비에 깔린 프로그램의 버전을 확인하고 업데이트 명령을 안내합니다. 개인 서버의 탭에는 그 서버에 떠 있는 프로젝트도 보입니다. 의견이 올려도 됨인 프로그램은 올리기 단추로 올립니다. 그 밖은 안내의 명령을 그 앞에 적힌 장비의 터미널에서 칩니다.",
};

// 떠 있는 것을 읽지 않는 서버의 탭 위 한 줄입니다.
const COMPANY_SERVER_NOTE = "회사 서버에 떠 있는 것은 아직 읽지 않습니다. 프로그램만 읽습니다.";
const THIS_SERVER_NOTE = "system-ops를 켠 장비에 떠 있는 것은 읽지 않습니다. 프로그램만 읽습니다.";

// 프로그램 관리 화면: 장비 탭(이 장비 / 다른 장비) → 내용.
// 탭은 늘 보입니다.
export function ProgramsPage({
  reports,
  config,
  error,
  now,
  refresh,
  reportError,
  checking,
  updates,
}: {
  reports: ReportsResponse | null;
  config: ConfigResponse | null;
  // 불러오기 오류 문구. 보고서 없이 오류만 있으면 오류 띠(위쪽)만 보이게 이 화면은 비워 둡니다.
  error: string | null;
  now: Date;
  // [Q1] 개인 서버 탭의 단추 둘이 씁니다.
  // 단추가 보낸 뒤 보고서와 설정을 다시 읽습니다.
  refresh: () => Promise<void>;
  // 단추가 받은 401을 위쪽으로 넘깁니다.
  reportError: (e: unknown) => void;
  // 점검이 도는 동안 참입니다. 그동안 단추를 끕니다.
  checking: boolean;
  // 화면 상태의 올리기입니다. 표의 단추와 그 아래 줄이 씁니다.
  updates: UpdatesApi;
}) {
  // 고른 탭의 id입니다. 그 탭이 없어졌으면(장비를 지움) 첫 탭으로 돌아갑니다.
  const [chosen, setChosen] = useState<string | null>(null);
  if (hasLoadError({ reports, error })) return null;
  // 설정을 모르면 이 장비와 탭이 틀리므로 위쪽 오류 글만 보이게 비워 둡니다.
  if (config === null) return null;

  const tabs = programTabs(config);
  const current = tabs.find((tab) => tab.id === chosen) ?? tabs[0];
  return (
    <section>
      <PageHeader title={PROGRAMS_INFO.title} description={PROGRAMS_INFO.description} />
      <Tabs value={current.id} onValueChange={setChosen}>
        <TabsList>
          {tabs.map((tab) => (
            <TabsTrigger key={tab.id} value={tab.id}>
              {tab.label}
              {tab.device && (
                <TabMarks reports={reports} device={tab.device} projects={config.projects} />
              )}
            </TabsTrigger>
          ))}
        </TabsList>
        {tabs.map((tab) => (
          <TabsContent key={tab.id} value={tab.id}>
            {(tab.view === "this" || tab.view === "device") && tab.device && (
              <DeviceTab
                reports={reports}
                config={config}
                device={tab.device}
                now={now}
                refresh={refresh}
                reportError={reportError}
                checking={checking}
                updates={updates}
              />
            )}
            {tab.view === "register" && <RegisterThis />}
          </TabsContent>
        ))}
      </Tabs>
    </section>
  );
}

// 장비 탭의 이름 뒤에 붙는 표시입니다. 조치가 필요한 결과가 있으면 그 수의 배지(숨은 글은 메뉴 배지처럼
// "조치 필요 N건"), 마지막 점검에서 닿지 못했거나 읽지 못했으면 그 글입니다. 장비는 읽었는데 떠 있는 것만 읽지 못했으면
// `일부 읽지 못함`입니다. 닿지 못함은 흐리게 보입니다.
function TabMarks({
  reports,
  device,
  projects,
}: {
  reports: ReportsResponse | null;
  device: DeviceView;
  // 설정의 프로젝트입니다. 조용한 예외를 셀 때 tabMark에 넘깁니다.
  projects: readonly ProjectView[];
}) {
  const { count, highest, reach, partial } = tabMark(reports, device, projects);
  return (
    <>
      {count > 0 && (
        <Badge variant={highest}>
          <span aria-hidden="true">{count}</span>
          <span className="sr-only">조치 필요 {count}건</span>
        </Badge>
      )}
      {reach && (
        <span className={reach === "unreachable" ? DIMMED : undefined}>{REACH_LABEL[reach]}</span>
      )}
      {partial && <span>{PARTIAL_LABEL}</span>}
    </>
  );
}

// 탭 위 한 줄입니다. 위에서부터 처음 맞는 것입니다. 회사 서버(이 장비여도)는 COMPANY_SERVER_NOTE, 이 장비인 개인 서버는 THIS_SERVER_NOTE,
// 같은 ssh 별칭의 회사 서버가 있는 개인 서버는 companyAliasNote, 그 밖(PC, 그 밖의 개인 서버)은 null입니다.
function deployNoteOf(device: DeviceView): string | null {
  if (device.kind !== "server") return null;
  if (device.scope === "company") return COMPANY_SERVER_NOTE;
  if (device.isThis) return THIS_SERVER_NOTE;
  return device.companyOnAlias.length > 0 ? companyAliasNote(device.companyOnAlias) : null;
}

// 장비 탭 하나의 내용입니다. 이 장비가 아니고 같은 ssh 별칭의 회사 서버가 없는 개인 서버는 ServerDeviceTab으로 그립니다.
// 그 밖은 한 줄이 있으면 DeviceContent 위에 둡니다. PC는 감싸지 않고 지금 그대로입니다.
function DeviceTab({
  reports,
  config,
  device,
  now,
  refresh,
  reportError,
  checking,
  updates,
}: {
  // 보고서입니다. DeviceContent에 그대로 넘깁니다.
  reports: ReportsResponse | null;
  // 설정입니다. DeviceContent에는 items를 넘깁니다.
  config: ConfigResponse;
  // 탭의 장비입니다.
  device: DeviceView;
  // 해 본 때와 읽은 때를 셀 때 씁니다.
  now: Date;
  // [Q1] 개인 서버 탭의 단추 둘이 씁니다.
  // ServerDeviceTab에만 넘깁니다. 단추가 보낸 뒤 보고서와 설정을 다시 읽습니다.
  refresh: () => Promise<void>;
  // 단추가 받은 401을 위쪽으로 넘깁니다.
  reportError: (e: unknown) => void;
  // 점검이 도는 동안 참입니다. 그동안 단추를 끕니다.
  checking: boolean;
  // 화면 상태의 올리기입니다. 표의 단추와 그 아래 줄이 씁니다.
  updates: UpdatesApi;
}) {
  // 이 장비가 아니고 같은 ssh 별칭의 회사 서버가 없는 개인 서버는 떠 있는 것까지 읽으므로 묶음의 틀로 그립니다(한 줄 없음).
  if (
    device.kind === "server" &&
    device.scope === "personal" &&
    !device.isThis &&
    device.companyOnAlias.length === 0
  ) {
    return (
      <ServerDeviceTab
        reports={reports}
        device={device}
        config={config}
        now={now}
        refresh={refresh}
        reportError={reportError}
        checking={checking}
        updates={updates}
      />
    );
  }
  const content = (
    <DeviceContent
      reports={reports}
      device={device}
      items={config.items}
      now={now}
      updates={updates}
      checking={checking}
    />
  );
  const note = deployNoteOf(device);
  if (note === null) return content;
  return (
    <div className="space-y-3">
      <p className={LINE_CLASS}>{note}</p>
      {content}
    </div>
  );
}

// 장비 탭의 내용입니다. 이 장비의 탭과 다른 장비의 탭이 함께 쓰고, 위에서부터 처음 맞는 것을 보입니다.
//  - 다른 장비: ssh 별칭 → 그 장비의 프로그램 항목 → 보고서 → 구역 → 닿았는지 → 읽은 결과
//  - 이 장비: 보고서 → 구역 → 닿았는지 → 등록 → 읽은 결과
// 이 장비는 ssh 없이 바로 읽으므로 별칭을 보지 않습니다. 등록이 없다는 글은 읽은 줄도 그 장비의 프로그램 항목도 없을 때만입니다.
// 읽은 결과는 읽은 때 아래에 끊긴 줄, PATH, 아직 점검하지 않은 프로그램의 글을 맞는 대로 두고, 줄이 있으면 표를 둡니다.
function DeviceContent({
  reports,
  device,
  items,
  now,
  updates,
  checking,
}: {
  reports: ReportsResponse | null;
  device: DeviceView;
  items: readonly ItemView[];
  // 해 본 때와 읽은 때, 읽지 못한 줄의 지난 값을 언제 읽었는지 셀 때 씁니다.
  now: Date;
  // 화면 상태의 올리기입니다. 표의 단추와 그 아래 줄이 씁니다.
  updates: UpdatesApi;
  // 점검이 도는 동안 참입니다. 그동안 올리기 단추를 끕니다.
  checking: boolean;
}) {
  const own = items.filter((item) => item.kind === "program" && item.device === device.name);
  // ssh 별칭이 없는 다른 장비의 탭입니다. 점검은 별칭이 있는 다른 장비만 읽으므로, 지난 구역이 남아 있어도 이 글이 먼저입니다.
  if (!device.isThis && device.ssh === null) {
    return <NoteWithLink text={noAliasNote(device.name)} />;
  }
  if (!device.isThis && own.length === 0) {
    return <NoteWithLink text={noProgramsOnMessage(device.name)} />;
  }
  const rows = programRows(reports, device, items, now);
  if (rows === null) return <EmptyState>{NO_REPORTS_MESSAGE}</EmptyState>;
  const section = deviceSectionOf(reports, device);
  if (section === null) {
    return (
      <EmptyState>{device.isThis ? NOT_CHECKED_MESSAGE : notReadMessage(device.name)}</EmptyState>
    );
  }
  if (section.state !== "read") {
    return (
      <NotReached
        device={device}
        section={section}
        rows={rows}
        now={now}
        updates={updates}
        checking={checking}
      />
    );
  }
  if (device.isThis && rows.length === 0 && own.length === 0) {
    return <NoteWithLink text={NO_PROGRAMS_MESSAGE} />;
  }
  // 읽은 구역에는 읽은 때가 늘 있습니다. 칸이 비어 있어도 줄이 빠지지 않게 해 본 때를 씁니다.
  const readAt = section.checkedAt ?? section.triedAt;
  const cut = section.programs.filter((program) => program.problem === "cut").length;
  const unchecked = uncheckedProgramCount(items, rows, device);
  return (
    <div className="space-y-3">
      <p className={LINE_CLASS}>{readMessage(readAt, now)}</p>
      {cut > 0 && <p className={LINE_CLASS}>{cutMessage(cut)}</p>}
      {section.shellPath === "failed" && (
        <p className={LINE_CLASS}>{pathFailedMessage(device.name)}</p>
      )}
      {section.shellPath === "unsupported" && (
        <p className={LINE_CLASS}>{pathUnsupportedMessage(device.name)}</p>
      )}
      {unchecked > 0 && <p className={LINE_CLASS}>{uncheckedMessage(unchecked)}</p>}
      {rows.length > 0 && <ProgramTable rows={rows} updating={{ updates, device, checking }} />}
      <UpdateLogGroup look={updateLogLook(section)} />
    </div>
  );
}

// 마지막 점검에서 닿지 못했거나 닿았지만 읽지 못한 장비입니다. 지난 결과(읽은 때와 줄)가 있으면 그 글 아래에
// 표를 흐리게 두고, 없으면 읽어 둔 결과가 없다고 합니다.
// 터미널에서 ssh를 해 보라는 글은 ssh로 닿지 못한 다른 장비에만 붙입니다. 닿았지만 읽지 못했으면 ssh는 된 것이고,
// 이 장비는 ssh 없이 읽습니다.
function NotReached({
  device,
  section,
  rows,
  now,
  updates,
  checking,
}: {
  device: DeviceView;
  section: DeviceSection;
  rows: ProgramRow[];
  now: Date;
  // 화면 상태의 올리기입니다. 흐린 표에는 단추가 없고 그 아래 줄만 남습니다.
  updates: UpdatesApi;
  // 점검이 도는 동안 참입니다.
  checking: boolean;
}) {
  const sshHint = sshHintOf(device, section);
  if (!hasKeptProgramRows(section, rows)) {
    return (
      <EmptyState>
        <p>{nothingReadMessage(device.name, section, now)}</p>
        {sshHint && <p className="mt-2">{sshHint}</p>}
      </EmptyState>
    );
  }
  return (
    <div className="space-y-3">
      <p className={LINE_CLASS}>
        {lastResultMessage(device.name, section, section.checkedAt, now)}
      </p>
      {sshHint && <p className={LINE_CLASS}>{sshHint}</p>}
      <ProgramTable rows={rows} dimmed updating={{ updates, device, checking }} />
      <UpdateLogGroup look={updateLogLook(section)} />
    </div>
  );
}

// 이 장비를 등록하라는 안내입니다. 등록은 설정 화면에서 합니다.
function RegisterThis() {
  return <NoteWithLink text={REGISTER_THIS_NOTE} />;
}
