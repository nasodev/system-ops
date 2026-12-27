// 프로그램 관리 화면의 계산입니다. 화면은 그리기만 합니다.
// 상태(status)는 Rust가 정해 보고서에 넣습니다(src/rules/program.rs). 여기서는 글과 안내 명령만 고릅니다.
import type {
  AheadOf,
  BotMark,
  BotRecord,
  DeviceReason,
  DeviceSection,
  DeviceState,
  DeviceView,
  Finding,
  Install,
  InstallKind,
  ItemView,
  NoUpdateReason,
  Opinion,
  OrderWhy,
  ProgramEnded,
  ProgramProblem,
  ProgramStatus,
  ProgramVersion,
  ProjectView,
  Report,
  ReportsResponse,
  Severity,
  UpdateLog,
  UpdateRecord,
  UpdateResult,
  UpdateRoute,
} from "../types";
import { deployLook, hasLinkableProjects } from "./deploy";
import { highestSeverity, menuBadgeFindings, timeAgo } from "./findings";

export const PROGRAM_STATUS_LABEL: Record<ProgramStatus, string> = {
  eol: "지원 종료",
  major: "메이저 뒤처짐",
  behind: "뒤처짐",
  latest: "최신",
  unknown: "최신 확인 안 함",
  // 그 장비에서 프로그램 파일을 찾지 못했습니다.
  absent: "없음",
  // 버전을 읽지 못했습니다.
  unread: "읽지 못함",
};

// 최신을 읽는 곳은 있는데 이번 점검에서 최신을 얻지 못한 줄의 배지 글과 이름 아래의 둘째 글입니다.
export const LATEST_MISSED_LABEL = "최신 못 읽음";
export const LATEST_MISSED_TEXT =
  "최신을 읽는 곳은 있지만 이번 점검에서 최신을 얻지 못했습니다. 조회가 실패했다면 위쪽의 조회 줄과 경고에 까닭이 보입니다.";

// 최신을 얻지 못했는지입니다. 상태가 unknown이고 칸이 true일 때뿐입니다.
function latestMissed(program: ProgramVersion): boolean {
  return program.status === "unknown" && program.latestMissed === true;
}

// 배지에 보일 글입니다. 최신을 얻지 못한 줄만 따로 부르고 나머지는 상태의 글입니다.
export function programStatusLabel(program: ProgramVersion): string {
  return latestMissed(program) ? LATEST_MISSED_LABEL : PROGRAM_STATUS_LABEL[program.status];
}

// 상태 배지의 색입니다.
export const PROGRAM_STATUS_VARIANT = {
  eol: "urgent",
  major: "medium",
  behind: "low",
  latest: "ok",
  unknown: "neutral",
  absent: "neutral",
  unread: "neutral",
} as const satisfies Record<ProgramStatus, "urgent" | "medium" | "low" | "ok" | "neutral">;

// 구역의 reason마다 한 문장입니다(설계 777~783). 닿지 못했거나 읽지 못한 장비의 글에 넣습니다.
export const REASON_TEXT: Record<DeviceReason, string> = {
  timeout: "시간 안에 답이 없었습니다.",
  "no-host": "ssh 별칭으로 장비를 찾지 못했습니다.",
  refused: "장비가 연결을 받지 않았습니다.",
  "no-route": "장비까지 가는 길이 없습니다. (꺼져 있거나 다른 네트워크에 있을 수 있습니다)",
  "host-key": "ssh가 그 장비의 호스트 키를 확인하지 못했습니다.",
  auth: "ssh 인증에 실패했습니다.",
  closed: "연결이 중간에 끊겼습니다.",
  "no-ssh": "system-ops를 켠 장비에 ssh 명령이 없습니다.",
  "bad-name": "ssh 별칭에 쓸 수 없는 글자가 있습니다.",
  other: "ssh가 실패했습니다.",
  "no-answer": "장비에 닿았지만 점검 답을 끝까지 받지 못했습니다.",
  "no-tools": "그 장비에 점검에 필요한 기본 명령(od, tr, head)이 없습니다.",
  "no-shell": "/bin/sh를 실행하지 못했습니다.",
};

// 줄의 problem마다 이름 아래의 글입니다(설계 796~804).
export const PROBLEM_TEXT: Record<ProgramProblem, string> = {
  "bad-command": "항목의 명령을 쓸 수 없습니다. 프로그램 이름이나 경로 하나만 적으세요",
  "no-path": "PATH를 읽지 못해 찾지 않았습니다",
  "no-access": "적어 둔 경로를 볼 권한이 없습니다",
  "not-executable": "파일은 있지만 실행할 수 없습니다",
  timeout: "버전을 묻는 명령이 10초 안에 끝나지 않아 멈췄습니다",
  "not-started": "프로그램을 시작하지 못했습니다",
  failed: "버전을 묻는 명령이 실패했습니다",
  "no-version": "답에서 버전을 찾지 못했습니다",
  cut: "장비의 답이 중간에 끊겼습니다",
};

// 없음 줄의 이름 아래 글입니다. 이름만 적은 항목은 셸의 PATH에서만 찾으므로, 다른 곳에 깔려 있으면 경로를 적어야 읽힙니다.
const ABSENT_BY_NAME = "셸의 PATH에서 찾지 못했습니다. 설치돼 있다면 항목의 명령에 경로를 적으세요";
// 경로를 적은 항목은 그 경로만 보므로 PATH 이야기를 하지 않습니다.
const ABSENT_BY_PATH = "적어 둔 경로에 파일이 없습니다";
// 다른 사본은 PATH에서 읽은 파일보다 뒤에 있어, 터미널에서 이름으로 부르면 읽은 파일이 실행됩니다.
const OTHER_COPY_NOTE = "PATH에서 뒤에 있어 터미널에서는 위의 파일이 실행됩니다.";

// detail을 괄호에 넣어 붙입니다. detail이 없으면 빈 괄호를 보이지 않게 괄호째 뺍니다.
function withDetail(label: string, detail: string | null): string {
  return detail ? `${label} (${detail})` : label;
}

// 설치 방법마다 설치 방법 칸의 글입니다. 포뮬러·캐스크·패키지·앱 이름과 pyenv의 버전만 글에 넣습니다.
const INSTALL_TEXT: Record<InstallKind, (detail: string | null) => string> = {
  "brew-formula": (detail) => withDetail("Homebrew", detail),
  "brew-cask": (detail) => withDetail("Homebrew cask", detail),
  "claude-npm-local": () => "Claude 예전 설치 (npm)",
  "claude-native": () => "Claude 설치 프로그램",
  "codex-standalone": () => "Codex 설치 프로그램",
  "npm-global": (detail) => withDetail("npm 전역", detail),
  nvm: () => "nvm",
  // shims 아래의 파일은 버전이 없습니다. 실행할 때 pyenv가 버전을 고릅니다.
  pyenv: (detail) => (detail ? `pyenv (${detail})` : "pyenv를 거쳐 실행"),
  rustup: () => "rustup",
  cargo: () => "cargo install",
  app: (detail) => withDetail("앱", detail),
  snap: () => "snap",
  system: () => "macOS에 들어 있음",
  package: () => "시스템 패키지 (apt 등)",
  "plain-file": () => "직접 둔 파일",
  unknown: () => "알 수 없음",
};

// 설치 방법 칸의 글입니다. null이면 "—", 표에 없는 낱말이면 "알 수 없음"입니다.
export function installText(install: Install | null): string {
  if (install === null) return "—";
  // 새 판의 보고서가 이 화면이 모르는 낱말을 보내도 깨지지 않게 합니다.
  return INSTALL_TEXT[install.kind]?.(install.detail) ?? "알 수 없음";
}

// timeAgo 뒤에 "에"를 붙입니다. "방금"은 그대로입니다.
export function timeAgoAt(iso: string, now: Date): string {
  const ago = timeAgo(iso, now);
  return ago === "방금" ? ago : `${ago}에`;
}

export type ProgramRow = {
  name: string;
  version: string | null;
  latest: string | null;
  status: ProgramStatus;
  // 배지에 보일 글입니다. 상태의 글이고, 최신을 얻지 못한 줄만 다릅니다.
  statusLabel: string;
  // 업데이트 안내 명령(finding의 suggestion). 없거나, 손대지 않음인 항목이라 거절될 system-ops 명령이면 null입니다. 화면은 보여 주고 복사만 합니다.
  suggestion: string | null;
  // 설치 방법 칸의 글입니다.
  installText: string;
  // 이름 아래의 작은 글(펼치는 줄이면 그 요약)입니다. 없으면 null입니다.
  note: string | null;
  // 펼치면 보이는 줄입니다. 비었으면 펼치지 않습니다.
  details: string[];
  // 이름 아래의 둘째 글입니다. 지원이 끝난 줄, 설치 버전이 읽어 온 최신보다 높은 줄, 최신을 얻지 못한 줄에 붙고, 없으면 null입니다.
  remark: string | null;
  // 취약점 줄의 글과 등급입니다. 취약점 결과가 없으면 null입니다.
  vuln: VulnLine | null;
  // 취약점을 다 확인하지 못한 줄인지입니다. 취약점 줄과 함께 참일 수 있습니다.
  vulnMissed: boolean;
  // 업데이트 방식 칸의 첫 줄(의견)입니다. 그 장비의 같은 이름 프로그램 항목이 없으면 null입니다.
  opinionLine: string | null;
  // 업데이트 방식 칸에서 의견과 올리기의 진행 아래의 줄(처리 봇에게 넘겨 기다리는 것)입니다. 없으면 null입니다.
  orderLine: string | null;
  // 업데이트 방식 칸의 넷째 줄(이름이 같은 가장 새 기록이나 봇이 한 일)입니다. 둘 다 없으면 null입니다.
  lastUpdate: string | null;
  // 넷째 줄을 흐리게 그릴지입니다. 이번에 읽은 구역인데 기록 칸이 지난 것일 때만 참입니다(닿지 못한 구역은 표 전체가 흐립니다).
  lastUpdateDimmed: boolean;
  // 업데이트 방식 칸의 다섯째 줄에서 안내 명령 앞에 놓는 글(어느 장비의 터미널에서 치는지)입니다. suggestion이 null이면 null입니다.
  guidePlace: string | null;
  // `올리기` 단추의 조건 1~3(설계 7.6)이 모두 참일 때만 그 장비 이름입니다. 4·5는 showsUpdateButton이 봅니다.
  update: { device: string } | null;
};

// 의견마다 보일 글입니다. 등록 화면의 항목과 업데이트 방식 칸의 첫 줄이 함께 씁니다.
export const OPINION_LABEL: Record<Opinion, string> = {
  notify: "봇에게 맡김",
  allow: "올려도 됨",
  never: "손대지 않음",
};

// 봇에게 맡긴 항목인데 봇이 깔지 않는 장비(회사 서버, ssh 별칭 없음)의 것이거나 장비가 정해지지 않았을 때의 글입니다.
export const TELL_ONLY_LABEL = "알리기만";

// 프로그램 항목의 의견을 보이는 글입니다. update가 없으면 봇에게 맡김으로 봅니다.
export function opinionLabel(item: ItemView): string {
  if (item.update === "never" || item.update === "allow") return OPINION_LABEL[item.update];
  return item.tellOnly === true || item.device === null ? TELL_ONLY_LABEL : OPINION_LABEL.notify;
}

// 올려도 됨인데 system-ops가 올리지 못하는 줄의 까닭 낱말마다 의견 뒤에 붙이는 글입니다.
export const NO_UPDATE_TEXT: Record<Exclude<NoUpdateReason, "unknown">, string> = {
  method: "이 설치 방법은 system-ops가 올리지 못합니다",
  daemon: "데몬을 지닌 프로그램은 system-ops가 올리지 않습니다",
  "other-source": "읽는 곳이 깔린 것과 달라 system-ops가 올리지 않습니다",
  "outside-home": "꾸러미 폴더가 홈 밖이라 system-ops가 올리지 않습니다",
  "company-server": "회사 서버는 system-ops가 올리지 않습니다",
  "company-alias": "회사 서버와 ssh 별칭이 같아 system-ops가 올리지 않습니다",
  "no-alias": "ssh 별칭이 없어 system-ops가 올리지 못합니다",
};

// 까닭 낱말이 없거나 이 화면이 모르는 낱말일 때의 글입니다.
export const NO_UPDATE_FALLBACK = "system-ops가 올리지 못합니다";

// system-ops 명령인 안내 앞의 글입니다. 그 명령은 system-ops를 켠 장비의 터미널에서 칩니다.
export const GUIDE_HERE = "system-ops를 켠 장비에서";

// 기록의 결과 낱말마다 보일 글입니다. 끝을 모름은 실패로 보이고, 모르는 낱말은 올림으로 보이지 않습니다.
export const UPDATE_RESULT_LABEL: Record<UpdateResult, string> = {
  done: "올림",
  failed: "실패",
  running: "도는 중",
  lost: "실패",
  unknown: "알 수 없음",
};

// 봇이 새 버전을 72시간 기다리지 않는 항목의 글입니다. 의견 뒤에 붙고, 넘긴 까닭의 `3일이 지남`을 대신합니다.
export const NO_WAIT_LABEL = "기다리지 않음";

// 업데이트 방식 칸의 첫 줄입니다. item은 그 장비의 같은 이름 프로그램 항목이고, 없으면 null입니다.
// 글은 opinionLabel의 것이고, 기다리지 않음을 켠 항목이면 그 글을, 올려도 됨인데 줄의 updatable.ok가 거짓이면 까닭을 이어 붙입니다.
// 칸이 없는 줄(읽지 못해 지난 값으로 채운 줄)은 까닭 없이 올려도 됨입니다.
export function opinionLine(item: ItemView | undefined, program: ProgramVersion): string | null {
  if (!item) return null;
  const opinion = opinionLabel(item);
  const label = item.noWait === true ? `${opinion} · ${NO_WAIT_LABEL}` : opinion;
  if (item.update !== "allow" || program.updatable?.ok !== false) return label;
  // 낱말로 글을 찾을 때는 제 열쇠만 봅니다. 이 화면이 모르는 낱말(constructor 같은 것도)은 대신하는 글입니다.
  const why = program.updatable.why;
  const reason =
    why !== undefined && why !== "unknown" && Object.hasOwn(NO_UPDATE_TEXT, why)
      ? NO_UPDATE_TEXT[why]
      : NO_UPDATE_FALLBACK;
  return `${label} · ${reason}`;
}

// 기록의 때를 화면을 보는 곳의 시각으로 "12월 16일 21:40" 꼴로 적습니다. 읽을 수 없는 글은 "—"입니다.
export function updateTime(iso: string): string {
  const at = new Date(iso);
  if (Number.isNaN(at.getTime())) return "—";
  const two = (n: number) => String(n).padStart(2, "0");
  return `${at.getMonth() + 1}월 ${at.getDate()}일 ${two(at.getHours())}:${two(at.getMinutes())}`;
}

// 처리 봇에게 넘긴 까닭의 낱말마다 보일 글입니다.
const ORDER_WHY_LABEL: Record<OrderWhy, string> = {
  settled: "3일이 지남",
  urgent: "급함",
};

// 처리 봇에게 넘겨 기다리는 것의 줄입니다. 그 항목에 넘긴 것이 없으면 null이고, 이 화면이 모르는 까닭 낱말은 그 마디를 뺍니다.
// 기다리지 않음을 켠 항목은 3일이 지나지 않았을 수 있어 `3일이 지남` 자리에 그 글을 적습니다.
export function orderLine(item: ItemView | undefined): string | null {
  const order = item?.order;
  if (!order) return null;
  const label = Object.hasOwn(ORDER_WHY_LABEL, order.why) ? ORDER_WHY_LABEL[order.why] : null;
  const why = item.noWait === true && order.why === "settled" ? NO_WAIT_LABEL : label;
  const parts = [`처리 봇에게 넘김: ${order.to}`, why, updateTime(order.at)];
  return parts.filter((part) => part !== null).join(" · ");
}

// 결과 낱말의 글입니다. 이 화면이 모르는 낱말은 알 수 없음입니다.
function updateResultLabel(result: UpdateResult): string {
  return Object.hasOwn(UPDATE_RESULT_LABEL, result)
    ? UPDATE_RESULT_LABEL[result]
    : UPDATE_RESULT_LABEL.unknown;
}

// 기록 칸이 이번 점검의 것이 아닌지입니다. 읽음과 없음 말고는 모두 지난 것으로 봅니다.
// 이 화면이 모르는 낱말(더 새 바이너리가 적은 보고서)도 이번에 읽은 것처럼 그리지 않기 위해서입니다.
function logIsPast(log: UpdateLog): boolean {
  return log.state !== "read" && log.state !== "absent";
}

// 봇이 자기 명령으로 한 일의 길 글입니다.
export const BOT_ROUTE_LABEL = "봇이 직접";

// 봇이 자기 명령으로 한 일의 표시마다 보일 글입니다. 표시는 점검이 읽은 버전과 견줘 붙인 것입니다.
export const BOT_MARK_LABEL: Record<BotMark, string> = {
  confirmed: "올림",
  mismatch: "실패 · 깔리지 않음",
  failed: "실패",
  pending: "확인 전",
  skipped: "하지 않음",
  unknown: "알 수 없음",
};

// 표시의 글입니다. 이 화면이 모르는 낱말은 알 수 없음입니다.
function botMarkLabel(mark: BotMark): string {
  return Object.hasOwn(BOT_MARK_LABEL, mark) ? BOT_MARK_LABEL[mark] : BOT_MARK_LABEL.unknown;
}

// 봇이 한 일의 버전 글입니다. 앞의 버전을 모르면 —입니다.
function botVersions(record: BotRecord): string {
  return `${record.from ?? "—"} → ${record.to}`;
}

// 봇의 것이 장비의 기록보다 앞에 놓이는지(늦은지)입니다. 때가 같으면 봇의 것이 먼저입니다. 글자가 아니라 때로 견줍니다.
function botComesFirst(bot: BotRecord, record: UpdateRecord): boolean {
  return !(new Date(record.at).getTime() > new Date(bot.at).getTime());
}

// 업데이트 방식 칸의 넷째 줄입니다. 구역의 기록 목록(새 것부터)에서 종류가 프로그램이고 이름이 글자 그대로 같은
// 처음 기록과, 봇이 한 일(새 것부터)에서 이름이 같은 처음 것 가운데 늦은 것으로 "<때>   <앞> → <찍은>   <결과>"를 짓습니다.
// 이 화면이 모르는 종류의 기록과, 봇이 하지 않기로 한 것과 모르는 표시(올려 본 것이 아님)는 건너뜁니다.
// now보다 뒤로 적힌 것(장비의 시계가 앞선 경우)은 세지 않습니다. Rust의 latest_try(src/rules/program.rs)와 같은 규칙입니다.
// 구역이 없거나 어느 쪽에도 그 이름의 것이 없으면 null입니다.
export function lastUpdateLine(
  section: DeviceSection | null,
  name: string,
  now: Date,
): string | null {
  const counts = (at: string) => new Date(at).getTime() <= now.getTime();
  const record = section?.updateLog?.records.find(
    (r) => r.kind === "program" && r.name === name && counts(r.at),
  );
  const bot = section?.botLog?.find(
    (b) => b.name === name && b.mark !== "skipped" && b.mark !== "unknown" && counts(b.at),
  );
  if (bot && (!record || botComesFirst(bot, record))) {
    return `${updateTime(bot.at)}   ${botVersions(bot)}   ${botMarkLabel(bot.mark)}`;
  }
  if (!record) return null;
  return `${updateTime(record.at)}   ${record.from} → ${record.to}   ${updateResultLabel(record.result)}`;
}

// 안내 명령 앞의 글입니다. 줄의 칸이 아니라 명령의 머리로 고릅니다. 읽지 못해 지난 값으로 채운 줄에는
// 칸이 없어도 이어 온 결과의 system-ops 명령은 남기 때문입니다.
export function guidePlace(suggestion: string, device: string): string {
  return suggestion.startsWith("system-ops ") ? GUIDE_HERE : `${device}에서`;
}

// 이 장비의 program.* finding 중 이 프로그램의 것입니다. id는 "program.eol:<장비 이름>/node" 모양이고, host는 장비 이름입니다.
function findingOf(
  findings: readonly Finding[],
  device: DeviceView,
  rule: "eol" | "outdated" | "vuln",
  name: string,
): Finding | undefined {
  return findings.find(
    (f) => f.host === device.name && f.id === `program.${rule}:${device.name}/${name}`,
  );
}

// 그 장비의 구분에 맞는 보고서입니다. 회사 장비는 회사 보고서(local.json), 개인 장비는 개인 보고서(personal.json)입니다.
// 없으면 null입니다.
export function reportOf(reports: ReportsResponse | null, device: DeviceView): Report | null {
  return (device.scope === "company" ? reports?.local : reports?.personal) ?? null;
}

// 그 장비의 구분인 보고서에서 장비 이름의 구역입니다. 보고서나 구역이 없으면 null입니다.
export function deviceSectionOf(
  reports: ReportsResponse | null,
  device: DeviceView,
): DeviceSection | null {
  return reportOf(reports, device)?.devices.find((section) => section.name === device.name) ?? null;
}

// 읽지 못한 줄에 남은 지난 버전과, 알면 그것을 읽은 때입니다. 지난 버전이 없으면 null입니다.
function lastValue(program: ProgramVersion, now: Date): string | null {
  if (!program.version) return null;
  const when = program.readAt ? ` (${timeAgo(program.readAt, now)})` : "";
  return `지난 값 ${program.version}${when}`;
}

// 이름 아래의 작은 글입니다. item은 그 장비의 같은 이름 프로그램 항목이고, 보일 조각이 없으면 null입니다.
export function programNote(
  program: ProgramVersion,
  item: ItemView | undefined,
  now: Date,
): string | null {
  // 없음 줄은 찾은 길에 따라 할 일을 알립니다. 항목의 명령(없으면 이름)에 /가 있으면 경로를 적은 항목입니다.
  if (program.status === "absent") {
    return item && (item.command ?? item.name).includes("/") ? ABSENT_BY_PATH : ABSENT_BY_NAME;
  }
  const others = program.others.length;
  const parts =
    program.status === "unread"
      ? [
          program.file,
          program.problem === null ? null : PROBLEM_TEXT[program.problem],
          lastValue(program, now),
        ]
      : [program.file, others > 0 ? `다른 사본 ${others}개` : null];
  // 모르는 조각(없거나 빈 값, 이 화면이 모르는 problem 낱말)은 빼고 잇습니다.
  const shown = parts.filter((part): part is string => Boolean(part));
  return shown.length > 0 ? shown.join(" · ") : null;
}

// 펼치면 보이는 줄입니다. 실제 파일(읽은 파일과 다를 때만 보고서에 있음), 다른 사본마다 한 줄,
// 다른 사본이 있으면 어느 것이 실행되는지의 차례입니다.
function programDetails(program: ProgramVersion): string[] {
  const lines = program.real ? [`실제 파일 ${program.real}`] : [];
  for (const other of program.others) {
    // 다른 사본의 실제 파일은 파일과 같거나 모르면 null입니다.
    const real = other.real ? ` → ${other.real}` : "";
    lines.push(`다른 사본 ${other.file}${real} · ${installText(other.install)}`);
  }
  if (program.others.length > 0) lines.push(OTHER_COPY_NOTE);
  return lines;
}

// 줄의 aheadOf마다 이름 아래의 글입니다. 설치 버전이 읽어 온 최신보다 높은 줄에 붙고, 낱말은 그 최신을 읽은 곳입니다.
const AHEAD_TEXT: Record<AheadOf, string> = {
  npm: "설치 버전이 npm에서 읽은 최신보다 높습니다.",
  github: "설치 버전이 GitHub 릴리스에서 읽은 최신보다 높습니다.",
  endoflife: "설치 버전이 endoflife.date에서 읽은 최신보다 높습니다.",
  item: "설치 버전이 항목에 적은 곳에서 읽은 최신보다 높습니다.",
};

// 줄의 ended로 짓는 이름 아래의 글입니다. 지원이 끝난 계열을 그 이름(27, 3.9)에 .x를 붙여 부르고,
// 끝난 날과 지원 중인 가장 새 버전은 아는 것만 적습니다.
function endedText(ended: ProgramEnded): string {
  const head = ended.on
    ? `${ended.cycle}.x는 ${ended.on}에 지원이 끝났습니다.`
    : `${ended.cycle}.x는 지원이 끝났습니다.`;
  return ended.newest ? `${head} 지원 중인 가장 새 버전은 ${ended.newest}입니다.` : head;
}

// 이름 아래의 둘째 글입니다. 줄에 ended가 있으면 지원이 끝났다는 글, 없고 aheadOf가 있으면 그 낱말의 글이고,
// 그것도 없고 최신을 얻지 못한 줄(상태가 unknown이고 latestMissed가 true)이면 그 글이고,
// 셋 다 아니면 null입니다. 버전은 다시 견주지 않습니다. 상태는 최신을 얻지 못한 줄을 가를 때만 봅니다.
// ended와 aheadOf는 값이 없으면 칸째 없습니다. 손으로 고친 보고서처럼 null로 와도 없는 칸으로 봅니다.
export function programRemark(program: ProgramVersion): string | null {
  if (program.ended) return endedText(program.ended);
  // 낱말로 글을 찾을 때는 제 열쇠만 봅니다. 이 화면이 모르는 낱말(constructor 같은 것도)에는 글이 없습니다.
  if (program.aheadOf && Object.hasOwn(AHEAD_TEXT, program.aheadOf)) {
    return AHEAD_TEXT[program.aheadOf];
  }
  if (latestMissed(program)) return LATEST_MISSED_TEXT;
  return null;
}

export const VULN_MISSED_TEXT = "취약점 확인 못 함";
export const VULN_MALICIOUS_TEXT = "악성으로 알려진 버전 · 지우고 비밀값을 바꾸세요";
export type VulnLine = { text: string; severity: Severity };

// 이름 아래의 취약점 줄입니다. 결과가 없으면 null이고, 등급은 결과의 것 그대로입니다.
// programVuln 칸이 없으면(null로 와도) 제목을 보입니다. 탭의 수에는 드는데 줄에 까닭이 없는 일을 막습니다.
export function vulnLine(finding: Finding | undefined): VulnLine | null {
  if (!finding) return null;
  const line = (text: string): VulnLine => ({ text, severity: finding.severity });
  const vuln = finding.programVuln;
  if (!vuln) return line(finding.title);
  if (vuln.malicious) return line(VULN_MALICIOUS_TEXT);
  const head = `취약점 ${vuln.count}개`;
  if (!vuln.fixed) return line(`${head} · 고친 버전 없음`);
  const rest = vuln.unfixed > 0 ? ` (없는 것 ${vuln.unfixed}개)` : "";
  return line(`${head} · 고친 버전 ${vuln.fixed}${rest}`);
}

// 장비 표의 줄들입니다. 그 장비 이름의 구역은 그 장비의 구분에 맞는 보고서에 있습니다.
// 보고서가 없으면 null, 있는데 프로그램이 없으면 빈 목록입니다.
// items는 설정의 항목(없음 줄의 글을 고름)이고, now는 지난 값의 읽은 때를 셀 때와 마지막 올리기에서 앞날의 기록을 뺄 때 씁니다.
export function programRows(
  reports: ReportsResponse | null,
  device: DeviceView,
  items: readonly ItemView[],
  now: Date,
): ProgramRow[] | null {
  const source = reportOf(reports, device);
  if (!source) return null;
  const section = deviceSectionOf(reports, device);
  return (section?.programs ?? []).map((program) => {
    // 취약점 결과는 섞지 않습니다. 이 값이 안내 명령과 `올리기` 단추를 정하기 때문입니다.
    const finding =
      findingOf(source.findings, device, "eol", program.name) ??
      findingOf(source.findings, device, "outdated", program.name);
    // 같은 이름의 프로그램을 다른 장비에도 등록할 수 있어 그 장비의 항목만 봅니다.
    const item = items.find(
      (i) => i.kind === "program" && i.device === device.name && i.name === program.name,
    );
    const command = finding?.suggestion ?? null;
    // 손대지 않음인 항목은 system-ops의 명령이 거절하므로 그 명령은 안내하지 않습니다. 다른 안내(brew upgrade 같은 것)는 둡니다.
    const refused = item?.update === "never" && command?.startsWith("system-ops ") === true;
    const suggestion = refused ? null : command;
    const lastUpdate = lastUpdateLine(section, program.name, now);
    return {
      name: program.name,
      version: program.version,
      latest: program.latest,
      status: program.status,
      statusLabel: programStatusLabel(program),
      suggestion,
      installText: installText(program.install),
      note: programNote(program, item, now),
      details: programDetails(program),
      remark: programRemark(program),
      vuln: vulnLine(findingOf(source.findings, device, "vuln", program.name)),
      vulnMissed: program.vulnMissed === true,
      opinionLine: opinionLine(item, program),
      orderLine: orderLine(item),
      lastUpdate,
      lastUpdateDimmed:
        lastUpdate !== null &&
        section?.state === "read" &&
        section.updateLog !== undefined &&
        logIsPast(section.updateLog),
      // 표가 안내 줄을 그리는 때(suggestion이 있을 때)만 앞 글을 고릅니다.
      guidePlace: suggestion ? guidePlace(suggestion, device.name) : null,
      // 그 장비의 항목의 의견이 올려도 됨이고, 줄이 올릴 수 있고, 뒤처짐이나 지원 종료 결과가 있을 때입니다.
      update:
        item?.update === "allow" && program.updatable?.ok === true && finding !== undefined
          ? { device: device.name }
          : null,
    };
  });
}

// 프로그램의 지난 줄이 남아 있는지입니다. 그 구역을 읽은 때가 있고 줄이 하나 이상일 때입니다.
export function hasKeptProgramRows(
  section: DeviceSection,
  rows: readonly ProgramRow[],
): section is DeviceSection & { checkedAt: string } {
  return section.checkedAt !== null && rows.length > 0;
}

// 등록한 프로그램 가운데 장비 표에 줄이 없는 것의 수입니다. 등록한 뒤 아직 점검하지 않은 프로그램입니다.
// 그 장비의 항목만 셉니다. 다른 장비와 장비가 정해지지 않은 항목은 이 표의 것이 아닙니다.
export function uncheckedProgramCount(
  items: readonly ItemView[],
  rows: readonly ProgramRow[],
  device: DeviceView,
): number {
  return items.filter(
    (item) =>
      item.kind === "program" &&
      item.device === device.name &&
      !rows.some((row) => row.name === item.name),
  ).length;
}

// 탭 이름 뒤의 상태 글입니다. 마지막 점검에서 닿지 못했거나, 닿았지만 읽지 못한 장비에 붙습니다.
export const REACH_LABEL: Record<Exclude<DeviceState, "read">, string> = {
  unreachable: "닿지 못함",
  unread: "읽지 못함",
};

// 장비는 읽었는데 떠 있는 것을 읽지 못한 서버의 탭 이름 뒤 글입니다.
export const PARTIAL_LABEL = "일부 읽지 못함";

// 프로그램 화면의 장비 탭 이름 뒤에 붙는 표시입니다.
export type TabMark = {
  // 그 장비의 조치가 필요한 프로그램 결과 수입니다.
  count: number;
  // 그 결과의 가장 높은 등급(배지 색)입니다. 결과가 없으면 null입니다.
  highest: Severity | null;
  // 구역의 state입니다. read이거나 구역이 없으면 null입니다.
  reach: Exclude<DeviceState, "read"> | null;
  // 장비는 읽었는데 떠 있는 것을 읽지 못했습니다(조용한 예외는 빼고). 구역이 read일 때만 참이라 reach와 함께 참이 되지 않습니다.
  partial: boolean;
};

// 그 장비의 탭 표시입니다. 그 장비의 구분인 보고서에서 host가 그 장비인 프로그램 결과를 메뉴 배지처럼 셉니다.
// 닿지 못해 지난 결과로 남은 것도 보고서에 있으니 셉니다. (장비가 꺼졌다고 수가 줄지 않게)
// projects는 설정의 프로젝트이고 조용한 예외(그 서버에서 이을 프로젝트가 있는지)를 셀 때만 씁니다.
export function tabMark(
  reports: ReportsResponse | null,
  device: DeviceView,
  projects: readonly ProjectView[],
): TabMark {
  const findings = menuBadgeFindings(reportOf(reports, device)?.findings ?? [], "program").filter(
    (f) => f.host === device.name,
  );
  const section = deviceSectionOf(reports, device);
  const state = section?.state;
  const look = section ? deployLook(section) : null;
  return {
    count: findings.length,
    highest: highestSeverity(findings),
    reach: state === "unreachable" || state === "unread" ? state : null,
    partial:
      look?.kind === "missed" &&
      !(
        look.deploy.state === "no-docker" &&
        look.deploy.readAt === null &&
        !hasLinkableProjects(projects, device)
      ),
  };
}

// 업데이트 기록 묶음에 보일 줄의 수입니다(새 것부터).
export const UPDATE_ROWS_SHOWN = 10;
export const NO_UPDATES_MESSAGE = "이 장비에 남은 업데이트 기록이 없습니다.";
export const UPDATES_UNREAD_MESSAGE = "이번 점검에서 기록을 읽지 못했습니다.";

// 기록의 길 낱말마다 보일 글입니다. 이 화면이 모르는 낱말은 "—"입니다.
export const UPDATE_ROUTE_LABEL: Record<UpdateRoute, string> = {
  direct: "직접",
  allowed: "의견대로",
  screen: "화면",
  unknown: "—",
};

// 실패한 기록의 까닭 글입니다. Rust의 failure_cause와 같은 차례, 같은 글입니다.
export function updateFailureText(record: UpdateRecord): string {
  if (record.timedOut) return "시간 초과";
  if (record.result === "lost") return "끝난 기록이 없습니다";
  if (typeof record.code === "number" && record.code !== 0) return `종료 코드 ${record.code}`;
  if (record.after) return `올린 뒤 버전이 ${record.after}입니다`;
  return "올린 뒤 버전을 읽지 못했습니다";
}

// 기록 한 줄의 결과 글입니다. 올림은 done일 때만이고, 모르는 낱말은 알 수 없음입니다.
export function updateResultText(record: UpdateRecord): string {
  if (record.result === "failed" || record.result === "lost") {
    return `실패 (${updateFailureText(record)})`;
  }
  return updateResultLabel(record.result);
}

export type UpdateLogRow = {
  key: string;
  at: string;
  name: string;
  versions: string;
  result: string;
  route: string;
};

export type UpdateLogLook = {
  // 머리 오른쪽의 글(읽은 때)입니다. 없으면 null입니다.
  readText: string | null;
  // 표 위의 한 줄입니다. 없으면 null입니다.
  note: string | null;
  rows: UpdateLogRow[];
  dimmed: boolean;
};

// 장비의 기록 한 줄입니다.
function logRow(record: UpdateRecord): Omit<UpdateLogRow, "key"> {
  return {
    at: updateTime(record.at),
    name: record.name,
    versions: `${record.from} → ${record.to}`,
    result: updateResultText(record),
    route: Object.hasOwn(UPDATE_ROUTE_LABEL, record.route)
      ? UPDATE_ROUTE_LABEL[record.route]
      : UPDATE_ROUTE_LABEL.unknown,
  };
}

// 봇이 자기 명령으로 한 일 한 줄입니다.
function botRow(record: BotRecord): Omit<UpdateLogRow, "key"> {
  return {
    at: updateTime(record.at),
    name: record.name,
    versions: botVersions(record),
    result: botMarkLabel(record.mark),
    route: BOT_ROUTE_LABEL,
  };
}

// 장비의 기록과 봇이 한 일을 때로 섞은 표의 줄들입니다. 두 목록은 저마다 새 것부터이고, 머리끼리 견줘 늦은 것부터 꺼냅니다.
// 한 목록 안의 차례는 바꾸지 않습니다. 장비의 기록은 파일의 차례라, 그 장비의 시계가 바뀌었으면 때의 차례와 다를 수 있습니다.
function mixedRows(records: readonly UpdateRecord[], botLog: readonly BotRecord[]): UpdateLogRow[] {
  const rows: UpdateLogRow[] = [];
  let nextRecord = 0;
  let nextBot = 0;
  while (rows.length < UPDATE_ROWS_SHOWN) {
    const record = records.at(nextRecord);
    const bot = botLog.at(nextBot);
    const key = String(rows.length);
    if (bot && (!record || botComesFirst(bot, record))) {
      rows.push({ key, ...botRow(bot) });
      nextBot += 1;
    } else if (record) {
      rows.push({ key, ...logRow(record) });
      nextRecord += 1;
    } else {
      break;
    }
  }
  return rows;
}

// 업데이트 기록 묶음의 모양입니다. 구역이 없거나, 기록 칸도 봇이 한 일도 없으면 null(묶음을 그리지 않습니다).
// 읽은 때와 읽지 못했다는 글, 흐림은 기록 칸의 것입니다. 봇이 한 일은 줄에만 섞입니다.
export function updateLogLook(section: DeviceSection | null): UpdateLogLook | null {
  if (!section) return null;
  const log = section.updateLog;
  const botLog = section.botLog ?? [];
  if (!log && botLog.length === 0) return null;
  const past = log !== undefined && logIsPast(log);
  const rows = mixedRows(log?.records ?? [], botLog);
  return {
    readText: log?.readAt ? `${updateTime(log.readAt)}에 읽음` : null,
    note: past ? UPDATES_UNREAD_MESSAGE : rows.length === 0 ? NO_UPDATES_MESSAGE : null,
    rows,
    dimmed: past || section.state !== "read",
  };
}
