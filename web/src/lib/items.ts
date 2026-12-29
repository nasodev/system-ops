// 등록 화면의 장비 항목(등록한 항목, 항목 추천)이 쓰는 이름표와, 양식 값을 서버로 보낼 요청 본문으로 바꾸는 함수입니다.
import type { AddItemRequest, EditItemRequest } from "../api";
import type {
  CandidateGroup,
  ItemCandidate,
  ItemKind,
  ItemView,
  KnownSourceView,
  Scope,
} from "../types";
import { installText } from "./programs";
import { FOLDER_REQUIRED, NAME_REQUIRED, orNull } from "./settings";

// 항목 종류의 화면 이름입니다.
export const ITEM_KIND_LABEL: Record<ItemKind, string> = {
  program: "프로그램",
  tool: "도구",
  "claude-plugin": "Claude 플러그인",
  marketplace: "마켓플레이스",
  skill: "스킬",
};

// 항목 추천 묶음의 화면 이름입니다.
export const GROUP_LABEL: Record<CandidateGroup, string> = {
  upgradable: "올릴 수 있음",
  noRemote: "원격이 없음",
  notTarget: "대상 아님",
};

// 원격 이름을 적지 않은 도구가 견주는 원격입니다.
export const DEFAULT_REMOTE = "origin";

// 항목 하나를 가리키는 쿼리입니다. 장비가 정해진 항목은 장비도 넣습니다. (같은 이름이 다른 장비에도 있을 수 있습니다) 이름의 @, /, 빈칸도 주소에 안전하게 넣습니다.
export function itemQuery(kind: ItemKind, name: string, device?: string | null): string {
  const query = `kind=${encodeURIComponent(kind)}&name=${encodeURIComponent(name)}`;
  return device ? `?device=${encodeURIComponent(device)}&${query}` : `?${query}`;
}

// 추천 후보를 그대로 등록하는 요청입니다. 서버는 종류에 맞지 않는 칸을 거절하므로 그 종류의 칸만 담습니다.
// 도구는 폴더·구분·원격 이름(이름은 서버가 폴더 이름으로 정합니다), 프로그램은 이름뿐(구분이 없습니다), 그 밖은 이름과 구분입니다.
// 회사로 잠긴 후보는 넘긴 구분과 상관없이 회사로 보냅니다.
export function candidateRequest(c: ItemCandidate, scope: Scope | undefined): AddItemRequest {
  const request: AddItemRequest = { kind: c.kind };
  if (c.kind === "tool") {
    if (c.path !== null) request.path = c.path;
  } else {
    request.name = c.name;
  }
  if (c.kind !== "program") {
    const chosen = c.scopeLocked ? "company" : scope;
    if (chosen !== undefined) request.scope = chosen;
  }
  if (c.kind === "tool" && c.remoteName !== null) request.remote = c.remoteName;
  return request;
}

// ---- 새 도구 ----

export type ToolFormValues = { path: string; name: string; scope: Scope; remote: string };

// 구분의 기본값은 프로젝트와 같이 회사입니다.
export const EMPTY_TOOL_FORM: ToolFormValues = { path: "", name: "", scope: "company", remote: "" };

export type ToolFormErrors = { path?: string };

export function toolErrors(values: ToolFormValues): ToolFormErrors {
  const errors: ToolFormErrors = {};
  if (values.path.trim() === "") errors.path = FOLDER_REQUIRED;
  return errors;
}

// 이름과 원격 이름은 비었으면 보내지 않습니다. (서버가 폴더 이름과 기본 원격으로 정합니다)
export function toolRequest(values: ToolFormValues): AddItemRequest {
  const request: AddItemRequest = { kind: "tool", path: values.path.trim(), scope: values.scope };
  const name = orNull(values.name);
  if (name !== null) request.name = name;
  const remote = orNull(values.remote);
  if (remote !== null) request.remote = remote;
  return request;
}

// ---- 새 프로그램 ----

// device는 장비 칸에서 마지막으로 고른 값입니다. 양식은 이 장비의 이름으로 시작하고, 이 장비가 없으면 "장비를 고르세요"인 빈 글로 시작합니다.
// 이 값이 장비 목록에 없으면(빈 글인 채 이 장비가 생김, 고른 장비의 이름이 바뀌거나 지워짐) 양식은 이 장비를 고른 것으로 보므로, 보낼 때는 양식이 정한 장비의 이름을 넣습니다.
export type ProgramFormValues = { device: string; name: string; command: string; source: string };

export const EMPTY_PROGRAM_FORM: ProgramFormValues = {
  device: "",
  name: "",
  command: "",
  source: "",
};

export type ProgramFormErrors = { name?: string };

export function programErrors(values: ProgramFormValues): ProgramFormErrors {
  const errors: ProgramFormErrors = {};
  if (values.name.trim() === "") errors.name = NAME_REQUIRED;
  return errors;
}

// 명령과 읽는 곳은 비었으면 보내지 않습니다. 프로그램에는 구분이 없습니다.
// 고른 장비가 이 장비면 device를 보내지 않습니다. (서버는 device가 없으면 이 장비로 등록합니다)
// thisDevice는 이 장비의 이름이고, 없으면 null입니다.
export function programRequest(
  values: ProgramFormValues,
  thisDevice: string | null,
): AddItemRequest {
  const request: AddItemRequest = { kind: "program", name: values.name.trim() };
  const command = orNull(values.command);
  if (command !== null) request.command = command;
  const source = orNull(values.source);
  if (source !== null) request.source = source;
  if (values.device !== "" && values.device !== thisDevice) request.device = values.device;
  return request;
}

// 이 장비에 등록한 프로그램 가운데, 고른 장비에 같은 이름의 프로그램이 아직 없는 것입니다. 설정 순서를 지킵니다.
// 장비가 정해지지 않은 프로그램은 이 장비의 것으로 세지 않습니다. (표에서도 이 장비의 줄과 따로 놓입니다)
export function programsMissingOn(
  items: readonly ItemView[],
  thisDevice: string,
  device: string,
): ItemView[] {
  const there = new Set(
    items.filter((i) => i.kind === "program" && i.device === device).map((i) => i.name),
  );
  return items.filter((i) => i.kind === "program" && i.device === thisDevice && !there.has(i.name));
}

// 이 장비의 프로그램을 다른 장비에 그대로 등록하는 요청입니다. 이름과 최신을 읽는 곳을 베낍니다.
// 명령은 /가 없을 때만 베낍니다. 경로는 이 장비의 경로라 그 장비에서는 맞지 않을 수 있기 때문입니다.
// 업데이트 방식은 베끼지 않습니다(새 항목은 update를 적지 않은 것입니다).
export function copyProgramRequest(item: ItemView, device: string): AddItemRequest {
  const request: AddItemRequest = { kind: "program", name: item.name, device };
  if (item.command && !item.command.includes("/")) request.command = item.command;
  if (item.source) request.source = item.source;
  return request;
}

// ---- 업데이트 방식 ----

// 프로그램 항목의 업데이트 방식을 보이는 글입니다. 프로그램 표의 업데이트 방식 칸과 같은 함수를 씁니다.
export { opinionLabel } from "./programs";

// 장비나 항목을 고친 답의 돌린 수(opinionsReverted)를 고친 구역의 상태 줄에 보일 글로 바꿉니다.
// 돌린 것이 없거나 답에 수가 없으면(이 화면보다 예전의 화면 서버) 보일 글이 없습니다.
export function opinionsRevertedText(count: number | undefined): string | null {
  if (count === undefined || count === 0) return null;
  return `올려도 됨 ${count}개가 꺼졌습니다. 다시 켜려면 터미널에서 system-ops item edit program <이름> --device <장비> --update allow를 치세요.`;
}

// ---- 수정 ----

// 수정 양식의 값입니다. 종류마다 보이는 칸만 씁니다. (프로그램: 명령·읽는 곳, 도구: 구분·폴더·원격 이름, 그 밖: 구분)
export type ItemEditValues = {
  scope: Scope;
  path: string;
  remote: string;
  command: string;
  source: string;
};

export type ItemEditErrors = { path?: string };

// 수정 양식의 처음 값입니다.
export function itemEditValuesOf(item: ItemView): ItemEditValues {
  return {
    scope: item.scope ?? "company",
    path: item.path ?? "",
    remote: item.remote ?? "",
    command: item.command ?? "",
    source: item.source ?? "",
  };
}

// 도구의 폴더는 비울 수 없습니다. (서버에는 폴더를 지우는 길이 없습니다)
export function itemEditErrors(item: ItemView, values: ItemEditValues): ItemEditErrors {
  const errors: ItemEditErrors = {};
  if (item.kind === "tool" && values.path.trim() === "") errors.path = FOLDER_REQUIRED;
  return errors;
}

// 그 종류가 고칠 수 있는 칸 가운데 바뀐 칸만 담습니다. 바뀐 것이 없으면 빈 본문입니다.
// 서버는 종류에 맞지 않는 칸을 null이라도 거절하므로, 명령·읽는 곳은 프로그램일 때만, 구분은 프로그램이 아닐 때만 봅니다.
// 비운 명령·읽는 곳은 null(지우기)입니다. 비운 원격 이름은 origin으로 견주고 보냅니다(이름표의 "없으면 origin").
// 회사로 잠긴 항목의 구분은 보내지 않습니다.
export function itemEditRequest(item: ItemView, values: ItemEditValues): EditItemRequest {
  const request: EditItemRequest = {};
  if (item.kind === "program") {
    const command = values.command.trim();
    if (command !== (item.command ?? "")) request.command = command === "" ? null : command;
    const source = values.source.trim();
    if (source !== (item.source ?? "")) request.source = source === "" ? null : source;
    return request;
  }
  if (!item.scopeLocked && values.scope !== (item.scope ?? "company")) {
    request.scope = values.scope;
  }
  if (item.kind === "tool") {
    const path = values.path.trim();
    if (path !== "" && path !== (item.path ?? "")) request.path = path;
    const remote = values.remote.trim() || DEFAULT_REMOTE;
    if (remote !== (item.remote ?? DEFAULT_REMOTE)) request.remote = remote;
  }
  return request;
}

// ---- 읽는 곳 칸 아래의 글 ----

// 이름이 비어 있을 때의 글입니다. (빈칸뿐인 이름도 빈 이름입니다)
export const SOURCE_HINT_EMPTY =
  "비우면 이름으로 정해진 곳에서 최신을 읽습니다. 이름을 적으면 그곳이 여기에 보입니다.";
// 목록에 없는 이름일 때의 글입니다.
export const SOURCE_HINT_UNKNOWN =
  "이 이름으로는 최신을 읽는 곳을 모릅니다. 비우면 깔린 버전만 보입니다.";

// 최신을 읽는 곳 칸 아래의 글입니다. 칸을 비우면 그 이름의 프로그램의 최신을 어디서 읽는지 말합니다. 새 프로그램 양식과 항목 수정 대화상자가 함께 씁니다.
// known은 설정 응답의 knownSources(이름으로 정해진 읽는 곳의 목록)입니다. 화면은 이 표를 따로 갖지 않습니다.
// 설정 응답에 목록이 없으면(이 화면보다 예전의 화면 서버) 글을 내지 않습니다.
// 이름은 앞뒤 빈칸만 떼고 글자 그대로 견줍니다. (Claude는 claude가 아닙니다)
// 목록에서 name이 같은 줄을 찾고, 이름을 객체의 열쇠로 쓰지 않습니다. (constructor 같은 이름도 목록에 없는 이름입니다)
// 설치 방법에 따라 갈리는 이름은 갈래를 목록의 차례대로 잇습니다. 설치 방법의 이름은 프로그램 표의 설치 방법 칸과 같은 글입니다.
export function sourceHint(
  name: string,
  known: readonly KnownSourceView[] | undefined,
): string | undefined {
  if (known === undefined) return undefined;
  const trimmed = name.trim();
  if (trimmed === "") return SOURCE_HINT_EMPTY;
  const found = known.find((k) => k.name === trimmed);
  if (found === undefined) return SOURCE_HINT_UNKNOWN;
  if (found.byInstall.length === 0) return `비우면 최신을 ${found.source}에서 읽습니다.`;
  const branches = found.byInstall
    .map(({ kind, source }) => `${installText({ kind, detail: null })}이면 ${source}`)
    .join(", ");
  return `비우면 설치 방법에 따라 읽는 곳이 다릅니다. ${branches}, 그 밖은 ${found.source}입니다.`;
}

// ---- 추천 묶음 ----

// 후보를 묶음별로 나눕니다. 받은 순서를 지키고, 숨긴 후보는 showHidden일 때만 넣습니다. 세 묶음은 비어도 모두 있습니다.
export function groupCandidates(
  cs: readonly ItemCandidate[],
  showHidden: boolean,
): Record<CandidateGroup, ItemCandidate[]> {
  const groups: Record<CandidateGroup, ItemCandidate[]> = {
    upgradable: [],
    noRemote: [],
    notTarget: [],
  };
  for (const c of cs) {
    if (c.hidden && !showHidden) continue;
    groups[c.group].push(c);
  }
  return groups;
}
