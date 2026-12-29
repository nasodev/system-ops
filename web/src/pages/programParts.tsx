// 프로그램 관리 화면의 장비 탭들이 함께 쓰는 글과 조각입니다.
import { use, type ReactNode } from "react";
import { CopyCommand } from "../components/CopyCommand";
import { EmptyState } from "../components/EmptyState";
import { SeverityBadge } from "../components/SeverityBadge";
import { Badge } from "../components/ui/badge";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "../components/ui/table";
import type { DeployLook, DotTone } from "../lib/deploy";
import { timeAgo } from "../lib/findings";
import {
  PROGRAM_STATUS_VARIANT,
  REASON_TEXT,
  timeAgoAt,
  VULN_MISSED_TEXT,
  type ProgramRow,
  type UpdateLogLook,
} from "../lib/programs";
import { hasUpdateLine, updateKey, type UpdatesApi } from "../lib/update";
import { RegisterGuideContext } from "../state/useRegisterGuide";
import type { DeviceSection, DeviceView } from "../types";
import { LINE_CLASS } from "./lineClasses";
import { UpdateButton, UpdateLine } from "./UpdateButton";

// 지금 것이 아닌 값을 흐리게 하는 클래스입니다.
export const DIMMED = "opacity-55";

// 점검은 등록한 프로그램만 봅니다. 등록은 설정 화면에서 합니다.
export const NO_PROGRAMS_MESSAGE = "등록한 프로그램이 없습니다";
// 이 장비를 등록·고친 뒤 아직 점검하지 않았을 때의 안내입니다. 점검은 저절로 다시 돌지 않습니다.
export const NOT_CHECKED_MESSAGE =
  '이 장비를 아직 점검하지 않았습니다. 위의 "지금 점검"을 누르세요';
// 프로그램을 등록한 뒤 아직 점검하지 않았을 때의 안내입니다. 등록해도 점검은 저절로 돌지 않습니다.
export function uncheckedMessage(count: number): string {
  return `등록한 프로그램 ${count}개를 아직 점검하지 않았습니다. 위의 "지금 점검"을 누르세요`;
}
// 그 장비에 등록한 프로그램이 없는 다른 장비의 탭입니다. 다른 장비에서는 등록한 프로그램만 읽습니다.
export function noProgramsOnMessage(device: string): string {
  return `${device} 장비에 등록한 프로그램이 없습니다`;
}
// 보고서에 그 장비 이름의 구역이 아직 없는 다른 장비의 탭입니다. 장비를 등록하거나 고친 뒤 아직 점검하지 않았습니다.
export function notReadMessage(device: string): string {
  return `${device} 장비를 아직 읽지 않았습니다. 위의 "지금 점검"을 누르세요`;
}
// 마지막 점검에서 무엇이 안 됐는지와 그 까닭입니다. 읽은 구역(state가 read)으로는 부르지 않습니다. (NotReached와 ServerDeviceTab이 씁니다)
// 까닭 문장은 뒤 문장과 띄어 쓰고, 까닭이 없으면 빈 글입니다.
function missed(section: DeviceSection): { verb: string; reason: string } {
  return {
    verb: section.state === "unreachable" ? "닿지 못했습니다" : "닿았지만 읽지 못했습니다",
    reason: section.reason === null ? "" : `${REASON_TEXT[section.reason]} `,
  };
}
// 마지막 점검에서 닿지 못했거나 닿았지만 읽지 못했고, 읽어 둔 결과도 없을 때입니다. 괄호 안은 해 본 때입니다.
export function nothingReadMessage(device: string, section: DeviceSection, now: Date): string {
  const { verb, reason } = missed(section);
  return `${device} 장비에 ${verb} (${timeAgo(section.triedAt, now)}). ${reason}읽어 둔 결과가 없습니다.`;
}
// 마지막 점검에서 닿지 못했거나 닿았지만 읽지 못했고, 지난 결과가 있을 때 흐린 표 위에 보입니다.
// 앞의 때는 해 본 때, 뒤의 때(checkedAt)는 지난 결과를 읽은 때입니다.
export function lastResultMessage(
  device: string,
  section: DeviceSection,
  checkedAt: string,
  now: Date,
): string {
  const { verb, reason } = missed(section);
  return `마지막 점검(${timeAgo(section.triedAt, now)})에서 ${device} 장비에 ${verb}. ${reason}아래는 ${timeAgoAt(checkedAt, now)} 읽은 결과입니다.`;
}
// ssh로 닿지 못한 다른 장비의 글 아래에 보입니다. 사용자가 같은 별칭으로 터미널에서 들어가 보면 까닭을 찾기 쉽습니다.
export function sshCheckMessage(alias: string): string {
  return `터미널에서 "ssh ${alias}"이 되는지 확인하세요.`;
}
// ssh로 닿지 못한 다른 장비의 글 아래에 붙는 글입니다. 닿았지만 읽지 못했거나 이 장비이거나 별칭이 없으면 null입니다.
export function sshHintOf(device: DeviceView, section: DeviceSection): string | null {
  return section.state === "unreachable" && !device.isThis && device.ssh !== null
    ? sshCheckMessage(device.ssh)
    : null;
}
// 서버 탭의 머리 줄(닿지 못했거나 읽지 못했고, 읽어 둔 것이 있을 때)입니다. 읽은 때는 묶음마다 말합니다.
export function serverLastMessage(device: string, section: DeviceSection, now: Date): string {
  const { verb, reason } = missed(section);
  return `마지막 점검(${timeAgo(section.triedAt, now)})에서 ${device} 장비에 ${verb}. ${reason}아래는 지난 결과입니다.`;
}
// 지난 값으로 그린 묶음 위의 글입니다.
export function lastReadMessage(at: string, now: Date): string {
  return `아래는 ${timeAgoAt(at, now)} 읽은 결과입니다.`;
}
// ssh 별칭이 없는 서버의 점선 상자 아래 한 줄입니다.
export function declaredUnreadMessage(count: number): string {
  return `이 서버에 떠 있다고 적은 프로젝트 ${count}개도 읽지 않습니다.`;
}
// 첫 묶음 위의 글입니다. boxed면 점선 상자(표 없음), 아니면 표 위의 줄입니다. 새 값이면 null입니다.
// declared는 그 서버에 떠 있다고 적은 프로젝트 수(device.projects.length)입니다.
export function deployLineText(
  look: DeployLook,
  declared: number,
  now: Date,
): { boxed: boolean; text: string } | null {
  switch (look.kind) {
    case "not-asked":
      return {
        boxed: true,
        text:
          declared > 0
            ? `이 서버에 떠 있다고 적은 프로젝트 ${declared}개를 아직 읽지 않았습니다. 위의 "지금 점검"을 누르세요.`
            : '이 서버에 떠 있는 것을 아직 읽지 않았습니다. 위의 "지금 점검"을 누르세요.',
      };
    case "fresh":
      return null;
    case "missed": {
      const head = `떠 있는 것을 읽지 못했습니다 (${timeAgo(look.deploy.triedAt, now)}). ${look.reason}`;
      return look.last === null
        ? { boxed: true, text: `${head} 읽어 둔 결과가 없습니다.` }
        : { boxed: false, text: `${head} ${lastReadMessage(look.last, now)}` };
    }
    case "kept":
      return look.last === null
        ? { boxed: true, text: "떠 있는 것은 읽어 둔 결과가 없습니다." }
        : { boxed: false, text: lastReadMessage(look.last, now) };
  }
}
// 읽은 장비의 탭에서 맨 위 줄입니다. 때는 읽은 때이고, 방금이면 "에"를 뺍니다.
export function readMessage(at: string, now: Date): string {
  return `${timeAgoAt(at, now)} 읽었습니다.`;
}
// 장비의 답이 중간에 끊겨 읽지 못한 줄(problem이 cut)이 있을 때입니다. 그런 줄은 읽지 못함으로 지난 값을 보입니다.
export function cutMessage(count: number): string {
  return `답이 중간에 끊겨 프로그램 ${count}개를 읽지 못했습니다. 지난 값을 그대로 보입니다.`;
}
// 셸 시작 파일에서 PATH를 읽지 못한 장비(shellPath가 failed)입니다. 이름만 적은 프로그램은 이번에 찾지 않았습니다.
export function pathFailedMessage(device: string): string {
  return `${device} 장비의 셸 시작 파일에서 PATH를 읽지 못했습니다. 이름만 적은 프로그램은 찾지 않았고, 경로를 적은 프로그램만 읽었습니다.`;
}
// PATH를 읽어 오지 못하는 셸(fish 등)을 쓰는 장비(shellPath가 unsupported)입니다. 점검할 때마다 이름만 적은 프로그램은
// 찾지 않으므로 경로를 적으라고 합니다.
export function pathUnsupportedMessage(device: string): string {
  return `${device} 장비의 셸에서는 PATH를 읽어 오지 못합니다. 이름만 적은 프로그램은 찾지 않았습니다. 항목의 명령에 경로를 적으세요.`;
}

// 탭 내용의 작은 회색 글 한 줄입니다. 값은 lineClasses.ts에 있고, 다른 장비 탭들이 여기서 가져가도록 다시 내보냅니다.
export { LINE_CLASS };

// 설정 화면(등록 화면)으로 가는 링크입니다.
// guideFor(설정에 적힌 장비 이름)를 받으면 누를 때 그 이름을 안내 띠에 건넵니다. 옮기는 기본 동작은 막지 않습니다.
export function RegisterLink({ guideFor }: { guideFor?: string }) {
  const showGuide = use(RegisterGuideContext);
  return (
    <a
      href="#settings"
      onClick={
        guideFor === undefined
          ? undefined
          : (e) => {
              if (e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
              showGuide(guideFor);
            }
      }
      className="text-accent underline focus-visible:outline-2 focus-visible:outline-accent"
    >
      등록 화면으로
    </a>
  );
}

// 안내 글과 그 아래 등록 화면으로 가는 링크입니다. 등록 화면에서 등록하거나 고치면 풀리는 안내에 씁니다.
export function NoteWithLink({ text }: { text: string }) {
  return (
    <EmptyState>
      <p>{text}</p>
      <p className="mt-2">
        <RegisterLink />
      </p>
    </EmptyState>
  );
}

// 묶음 하나입니다. 제목과 회색 글 (수), 그 아래 내용입니다. aria-label로 제목을 달아 화면 읽기 프로그램과 시험이 찾습니다.
// 수는 표를 그릴 때만 넘기고 그 표의 줄 수입니다(배지가 아닙니다).
export function TabGroup({
  title,
  count,
  aside,
  children,
}: {
  // 묶음의 제목입니다. section의 aria-label이기도 합니다.
  title: string;
  // 표의 줄 수입니다. 표가 없으면 넘기지 않습니다.
  count?: number;
  // 제목 줄 오른쪽의 회색 글입니다.
  aside?: string;
  // 제목 아래의 내용입니다.
  children: ReactNode;
}) {
  return (
    <section aria-label={title} className="min-w-0 space-y-3 rounded-lg border border-border p-3">
      <div className="flex flex-wrap items-center gap-2">
        <h2 className="text-sm font-semibold">{title}</h2>
        {count !== undefined && <span className="text-xs text-muted-foreground">({count})</span>}
        {aside !== undefined && (
          <span className="ml-auto text-xs text-muted-foreground">{aside}</span>
        )}
      </div>
      {children}
    </section>
  );
}

// 서버 탭의 묶음 제목입니다. 업데이트 기록은 장비 탭도 씁니다.
export const GROUP_TITLE = {
  deployed: "떠 있는 프로젝트",
  unregistered: "등록하지 않은 것",
  programs: "프로그램",
  updates: "업데이트 기록",
} as const;

// 업데이트 기록 묶음입니다. 장비 탭과 서버 탭이 함께 씁니다. 글은 programs.ts가 고르고 여기서는 그리기만 합니다.
// look이 null(구역에 기록 칸도 봇이 한 일도 없음)이면 아무것도 그리지 않습니다.
export function UpdateLogGroup({ look }: { look: UpdateLogLook | null }): ReactNode {
  if (look === null) return null;
  return (
    <TabGroup
      title={GROUP_TITLE.updates}
      count={look.rows.length > 0 ? look.rows.length : undefined}
      aside={look.readText ?? undefined}
    >
      {look.note !== null && <p className={LINE_CLASS}>{look.note}</p>}
      {look.rows.length > 0 && (
        <Table className={look.dimmed ? DIMMED : undefined}>
          <TableHeader>
            <TableRow>
              <TableHead>때</TableHead>
              <TableHead>이름</TableHead>
              <TableHead>버전</TableHead>
              <TableHead>결과</TableHead>
              <TableHead>길</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {look.rows.map((row) => (
              <TableRow key={row.key}>
                <TableCell>{row.at}</TableCell>
                {/* 고쳐 적은 이름은 200자까지 길어 안의 글이 제 class로 어디서나 줄을 바꿉니다. */}
                <TableCell>
                  <div className="break-all whitespace-normal">{row.name}</div>
                </TableCell>
                <TableCell>{row.versions}</TableCell>
                <TableCell>{row.result}</TableCell>
                <TableCell>{row.route}</TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
    </TabGroup>
  );
}

// 이름 아래의 작은 회색 글입니다. 읽은 파일은 경로가 길어 칸으로 두지 않고 여기에 보입니다.
const NOTE_CLASS = "mt-0.5 text-xs break-all text-muted-foreground";
// 이름 아래의 둘째 글입니다. 문장이라 경로용 줄바꿈(break-all)을 빼, 날짜와 버전이 가운데서 끊기지 않게 합니다.
// 이름 칸에 준 whitespace-normal은 TableCell의 whitespace-nowrap에 가려 듣지 않으므로 이 글이 제 class로 줄을 바꾸고, 낱말 사이에서만 끊습니다(break-keep). 그래서 긴 글이 표를 옆으로 밀지 않습니다.
export const REMARK_CLASS = "mt-0.5 text-xs break-keep whitespace-normal text-muted-foreground";

// 점(●)의 색입니다. 점은 늘 aria-hidden이고 옆에 같은 뜻의 글이 있습니다. 서버 탭과 서비스 칸이 함께 씁니다.
export const DOT_COLOR = {
  ok: "text-ok",
  low: "text-sev-low",
  medium: "text-sev-medium",
  high: "text-sev-high",
  urgent: "text-sev-urgent",
  neutral: "text-muted-foreground",
} as const satisfies Record<DotTone, string>;

// 서버 폴더와 이미지 글입니다. 경로라 어디서나 줄을 바꿉니다.
export const PATH_CLASS =
  "mt-0.5 text-xs break-all whitespace-normal text-muted-foreground max-w-[24rem]";

// 단추를 그리는 표에 넘기는 값입니다. device는 그 표의 장비이고 설정(/api/config)의 값입니다. 없으면 단추도 줄도 그리지 않습니다.
export type TableUpdates = { updates: UpdatesApi; device: DeviceView; checking: boolean };

// 장비의 프로그램 표입니다. dimmed는 닿지 못했거나 읽지 못한 장비의 지난 결과라 표 전체를 흐리게 보입니다.
// updating이 있으면 업데이트 방식 칸에 올리기 단추와 그 아래 줄을 그립니다.
export function ProgramTable({
  rows,
  dimmed = false,
  updating,
}: {
  rows: ProgramRow[];
  dimmed?: boolean;
  updating?: TableUpdates;
}) {
  return (
    <Table className={dimmed ? DIMMED : undefined}>
      <TableHeader>
        <TableRow>
          <TableHead>이름</TableHead>
          <TableHead>설치 버전</TableHead>
          <TableHead>최신</TableHead>
          <TableHead>상태</TableHead>
          <TableHead>설치 방법</TableHead>
          <TableHead>업데이트 방식</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {rows.map((row) => {
          // 읽지 못한 줄의 버전과 최신은 지난 값이라 제 칸에 흐리게 남깁니다.
          const last = row.status === "unread" ? DIMMED : undefined;
          return (
            <TableRow key={row.name}>
              <TableCell className="whitespace-normal">
                <div className="font-medium">{row.name}</div>
                <ProgramNote row={row} />
                {/* 둘째 글은 읽은 파일의 글(펼치는 상자면 상자 전체) 뒤에 따로 선 줄이라 접히지 않습니다. */}
                {row.remark && <div className={REMARK_CLASS}>{row.remark}</div>}
                {/* 취약점 줄은 지원 종료의 글과 함께 보이도록 둘째 글과 따로 선 줄입니다. 아래의 두 줄은 함께 보일 수 있습니다. */}
                {row.vuln && (
                  <div className={REMARK_CLASS}>
                    <span className="wrap-anywhere">{row.vuln.text}</span>{" "}
                    <SeverityBadge severity={row.vuln.severity} />
                  </div>
                )}
                {row.vulnMissed && <div className={REMARK_CLASS}>{VULN_MISSED_TEXT}</div>}
              </TableCell>
              <TableCell className={last}>{row.version ?? "—"}</TableCell>
              <TableCell className={last}>{row.latest ?? "—"}</TableCell>
              <TableCell>
                <Badge variant={PROGRAM_STATUS_VARIANT[row.status]}>{row.statusLabel}</Badge>
              </TableCell>
              <TableCell>{row.installText}</TableCell>
              <TableCell>
                <UpdateWay row={row} dimmed={dimmed} updating={updating} />
              </TableCell>
            </TableRow>
          );
        })}
      </TableBody>
    </Table>
  );
}

// 업데이트 방식 칸입니다. 위에서부터 업데이트 방식의 글(끝에 올리기 단추), 올리기의 진행이나 결과, 처리 봇에게 넘긴 것, 마지막 결과,
// 안내 명령의 다섯 줄이고 없는 줄은 건너뜁니다. 다섯 다 없으면 "—"입니다(항목을 지운 뒤에도 도는 줄은 보입니다).
// 글은 programs.ts와 update.ts가 고르고 여기서는 그리기만 합니다. 복사되는 글은 안내 명령 그대로이고 앞 글은 복사하지 않습니다.
// 단추와 그 아래 줄은 updating이 있을 때만 그립니다.
function UpdateWay({
  row,
  dimmed,
  updating,
}: {
  row: ProgramRow;
  dimmed: boolean;
  updating: TableUpdates | undefined;
}) {
  // 그 줄의 진행이나 결과·오류 글이 있는지입니다. 열쇠는 UpdateLine과 같이 표의 장비 이름으로 짓습니다.
  const hasLine =
    updating !== undefined &&
    hasUpdateLine(updating.updates, updateKey(updating.device.name, row.name));
  if (
    row.opinionLine === null &&
    row.orderLine === null &&
    row.lastUpdate === null &&
    !row.suggestion &&
    !hasLine
  ) {
    return "—";
  }
  return (
    <>
      {/* 칸의 whitespace-nowrap을 이 줄과 업데이트 방식의 글이 제 class로 풀어, 긴 글이 낱말 사이에서 줄을 바꾸고 표를 옆으로 밀지 않습니다. */}
      {row.opinionLine !== null && (
        <div className="flex flex-wrap items-center gap-2 break-keep whitespace-normal">
          <span className="break-keep whitespace-normal">{row.opinionLine}</span>
          {updating && <UpdateButton row={row} dimmed={dimmed} updating={updating} />}
        </div>
      )}
      {updating && (
        <UpdateLine row={row} device={updating.device.name} updates={updating.updates} />
      )}
      {row.orderLine !== null && (
        <div className="break-keep whitespace-normal">{row.orderLine}</div>
      )}
      {/* 세 칸 띄운 글이 접히지 않게 공백을 그대로 둡니다. 이번에 읽은 표에서 기록 칸만 지난 것이면 흐리게 보입니다. */}
      {row.lastUpdate !== null && (
        <div className={`${LINE_CLASS} whitespace-pre${row.lastUpdateDimmed ? ` ${DIMMED}` : ""}`}>
          {row.lastUpdate}
        </div>
      )}
      {row.suggestion && (
        <span className="inline-flex items-center gap-2">
          <span className={LINE_CLASS}>{row.guidePlace}</span>
          <CopyCommand text={row.suggestion} />
        </span>
      )}
    </>
  );
}

// 이름 아래의 글입니다. 펼칠 줄이 있으면 <details>(브라우저 기본 상자라 상태를 들지 않고, 처음에는 접혀 있음)이고
// 이름 아래의 글이 그 요약입니다.
function ProgramNote({ row }: { row: ProgramRow }) {
  if (row.details.length > 0) {
    return (
      <details className={NOTE_CLASS}>
        <summary className="cursor-pointer">{row.note}</summary>
        {row.details.map((line, index) => (
          // key: 같은 글의 줄이 둘일 수 있어 순서 번호를 씁니다. (줄은 보고서를 읽을 때마다 통째로 바뀝니다)
          <div key={index}>{line}</div>
        ))}
      </details>
    );
  }
  if (row.note === null) return null;
  return <div className={NOTE_CLASS}>{row.note}</div>;
}
