// 이 장비가 아닌 개인 서버의 탭입니다. 위에서부터 처음 맞는 것을 그리고, 읽어 둔 것이 있으면 묶음(떠 있는 프로젝트, 등록하지 않은 것, 프로그램, 업데이트 기록)을 차례로 둡니다. 판정은 lib의 함수가 하고 여기서는 그리기만 합니다.
import { EmptyState, NO_REPORTS_MESSAGE } from "../components/EmptyState";
import { deployLook, deployRows, deployTableOf, lastReadAtOf, placeFindings } from "../lib/deploy";
import { noAliasNote } from "../lib/devices";
import {
  deviceSectionOf,
  hasKeptProgramRows,
  programRows,
  reportOf,
  uncheckedProgramCount,
  updateLogLook,
  type ProgramRow,
} from "../lib/programs";
import type { UpdatesApi } from "../lib/update";
import type {
  ConfigResponse,
  DeviceSection,
  DeviceView,
  ItemView,
  ReportsResponse,
} from "../types";
import { DeployedProjects, UnmatchedFindings } from "./DeployedProjects";
import { UnregisteredDeploys } from "./UnregisteredDeploys";
import {
  GROUP_TITLE,
  LINE_CLASS,
  NoteWithLink,
  ProgramTable,
  TabGroup,
  UpdateLogGroup,
  cutMessage,
  declaredUnreadMessage,
  deployLineText,
  lastReadMessage,
  noProgramsOnMessage,
  notReadMessage,
  nothingReadMessage,
  pathFailedMessage,
  pathUnsupportedMessage,
  readMessage,
  serverLastMessage,
  sshHintOf,
  uncheckedMessage,
} from "./programParts";

// 프로그램 묶음에서, 등록한 프로그램은 있는데 지난 줄이 없을 때의 점선 상자 글입니다.
const NO_PROGRAM_RESULT = "프로그램은 읽어 둔 결과가 없습니다.";

export function ServerDeviceTab({
  reports,
  device,
  config,
  now,
  refresh,
  reportError,
  checking,
  updates,
}: {
  // 보고서입니다. 이 서버의 구역은 개인 보고서에 있습니다.
  reports: ReportsResponse | null;
  // 종류가 서버, 구분이 개인이고 이 장비가 아닌 장비입니다.
  device: DeviceView;
  // 설정입니다. 프로그램 묶음은 items를, 뒤의 묶음은 projects를 씁니다.
  config: ConfigResponse;
  // 해 본 때와 읽은 때를 셀 때 씁니다.
  now: Date;
  // [Q1] 개인 서버 탭의 단추 둘이 씁니다.
  // 단추가 보낸 뒤 보고서와 설정을 다시 읽습니다.
  refresh: () => Promise<void>;
  // 단추가 받은 401을 위쪽으로 넘깁니다.
  reportError: (e: unknown) => void;
  // 점검이 도는 동안 참입니다. 그동안 단추를 끕니다.
  checking: boolean;
  // 화면 상태의 올리기입니다. 프로그램 묶음의 표의 단추와 그 아래 줄이 씁니다.
  updates: UpdatesApi;
}) {
  // 점검은 별칭이 있는 다른 장비만 읽으므로, 지난 구역이 남아 있어도 이 글이 먼저이고 묶음은 그리지 않습니다.
  if (device.ssh === null) {
    return (
      <div className="space-y-3">
        <NoteWithLink text={noAliasNote(device.name)} />
        {device.projects.length > 0 && (
          <p className={LINE_CLASS}>{declaredUnreadMessage(device.projects.length)}</p>
        )}
      </div>
    );
  }
  const rows = programRows(reports, device, config.items, now);
  if (rows === null) return <EmptyState>{NO_REPORTS_MESSAGE}</EmptyState>;
  const section = deviceSectionOf(reports, device);
  if (section === null) return <EmptyState>{notReadMessage(device.name)}</EmptyState>;

  const look = deployLook(section);
  // 읽어 둔 것: 프로그램의 지난 줄이 있거나 떠 있는 것을 다 읽은 적이 있습니다.
  const kept = hasKeptProgramRows(section, rows) || lastReadAtOf(look) !== null;
  const sshHint = sshHintOf(device, section);
  if (section.state !== "read" && !kept) {
    return (
      <EmptyState>
        <p>{nothingReadMessage(device.name, section, now)}</p>
        {sshHint && <p className="mt-2">{sshHint}</p>}
      </EmptyState>
    );
  }

  // 첫 묶음 위의 글입니다. boxed는 그 글을 점선 상자에 넣을지만 정합니다.
  const deployLine = deployLineText(look, device.projects.length, now);
  // 첫 묶음의 표와 둘째 묶음이 함께 쓰는 칸과 표의 줄입니다. 다 읽은 적이 없으면 null이고 둘 다 그리지 않습니다.
  const table = deployTableOf(look);
  const deployed =
    table === null
      ? null
      : { ...table, rows: deployRows(table.deploy, config.projects, device.name) };
  // 그 장비의 구분인 보고서(개인 보고서)의 결과입니다. 이 서버의 deploy.*만 묶음 안에 그리고, 탭의 수가 센 것이 빠지지 않게 합니다.
  const findings = reportOf(reports, device)?.findings ?? [];
  return (
    <div className="space-y-3">
      {section.state !== "read" ? (
        <>
          <p className={LINE_CLASS}>{serverLastMessage(device.name, section, now)}</p>
          {sshHint && <p className={LINE_CLASS}>{sshHint}</p>}
        </>
      ) : (
        // 읽은 구역에는 읽은 때가 늘 있습니다. 칸이 비어 있어도 줄이 빠지지 않게 해 본 때를 씁니다.
        <p className={LINE_CLASS}>{readMessage(section.checkedAt ?? section.triedAt, now)}</p>
      )}
      {/* 묶음 제목의 수는 그린 표의 줄 수입니다. 줄이 없어 점선 상자를 그리면 수를 넘기지 않습니다. */}
      <TabGroup
        title={GROUP_TITLE.deployed}
        count={deployed !== null && deployed.rows.length > 0 ? deployed.rows.length : undefined}
      >
        {deployLine !== null &&
          (deployLine.boxed ? (
            <>
              <EmptyState>{deployLine.text}</EmptyState>
              {/* 표가 없어도 이 서버의 deploy.* 결과는 줄을 찾지 못한 결과로 보입니다. */}
              <UnmatchedFindings findings={placeFindings(findings, device.name, []).unmatched} />
            </>
          ) : (
            <p className={LINE_CLASS}>{deployLine.text}</p>
          ))}
        {deployed !== null && (
          <DeployedProjects
            server={device.name}
            deploy={deployed.deploy}
            rows={deployed.rows}
            fresh={deployed.fresh}
            findings={findings}
            reportProjects={reportOf(reports, device)?.projects ?? []}
            configProjects={config.projects}
            now={now}
          />
        )}
      </TabGroup>
      {/* [Q1] 등록하지 않은 것 묶음입니다. 첫 묶음의 표와 같은 칸이 있을 때(떠 있는 것을 다 읽은 적이 있을 때)만 그리고, 그 칸의 때와 새 값인지를 씁니다. */}
      {deployed !== null && (
        <UnregisteredDeploys
          deploy={deployed.deploy}
          readAt={deployed.readAt}
          server={device.name}
          projects={config.projects}
          fresh={deployed.fresh}
          now={now}
          checking={checking}
          refresh={refresh}
          reportError={reportError}
        />
      )}
      <ProgramGroup
        device={device}
        section={section}
        rows={rows}
        items={config.items}
        now={now}
        updates={updates}
        checking={checking}
      />
      <UpdateLogGroup look={updateLogLook(section)} />
    </div>
  );
}

// 셋째 묶음(프로그램)입니다.
function ProgramGroup({
  device,
  section,
  rows,
  items,
  now,
  updates,
  checking,
}: {
  // 탭의 서버입니다.
  device: DeviceView;
  // 보고서에 있는 그 서버의 구역입니다.
  section: DeviceSection;
  // 그 구역의 프로그램 줄입니다.
  rows: ProgramRow[];
  // 설정의 항목입니다. 그 서버에 등록한 프로그램을 셉니다.
  items: readonly ItemView[];
  // 읽은 때를 셀 때 씁니다.
  now: Date;
  // 화면 상태의 올리기입니다. 표의 단추와 그 아래 줄이 씁니다.
  updates: UpdatesApi;
  // 점검이 도는 동안 참입니다. 그동안 올리기 단추를 끕니다.
  checking: boolean;
}) {
  const own = items.filter((item) => item.kind === "program" && item.device === device.name);
  // 그 서버에 등록한 프로그램이 없다는 글은 어느 때나 이 묶음 안에 있고, 탭을 끝내지 않습니다.
  if (own.length === 0) {
    return (
      <TabGroup title={GROUP_TITLE.programs}>
        <NoteWithLink text={noProgramsOnMessage(device.name)} />
      </TabGroup>
    );
  }
  if (section.state === "read") {
    const cut = section.programs.filter((program) => program.problem === "cut").length;
    const unchecked = uncheckedProgramCount(items, rows, device);
    return (
      <TabGroup title={GROUP_TITLE.programs} count={rows.length > 0 ? rows.length : undefined}>
        {cut > 0 && <p className={LINE_CLASS}>{cutMessage(cut)}</p>}
        {section.shellPath === "failed" && (
          <p className={LINE_CLASS}>{pathFailedMessage(device.name)}</p>
        )}
        {section.shellPath === "unsupported" && (
          <p className={LINE_CLASS}>{pathUnsupportedMessage(device.name)}</p>
        )}
        {unchecked > 0 && <p className={LINE_CLASS}>{uncheckedMessage(unchecked)}</p>}
        {rows.length > 0 && <ProgramTable rows={rows} updating={{ updates, device, checking }} />}
      </TabGroup>
    );
  }
  // 닿지 못했거나 읽지 못한 구역입니다. 지난 줄이 있으면 흐린 표, 없으면 읽어 둔 결과가 없다고 합니다.
  if (hasKeptProgramRows(section, rows)) {
    return (
      <TabGroup title={GROUP_TITLE.programs} count={rows.length}>
        <p className={LINE_CLASS}>{lastReadMessage(section.checkedAt, now)}</p>
        <ProgramTable rows={rows} dimmed updating={{ updates, device, checking }} />
      </TabGroup>
    );
  }
  return (
    <TabGroup title={GROUP_TITLE.programs}>
      <EmptyState>{NO_PROGRAM_RESULT}</EmptyState>
    </TabGroup>
  );
}
