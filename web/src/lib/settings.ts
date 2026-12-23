// 설정 화면의 추가·수정 양식 값을 검사하고, 서버로 보낼 요청 본문으로 바꿉니다.
import type {
  AddDeviceRequest,
  AddProjectRequest,
  EditDeviceRequest,
  EditProjectRequest,
} from "../api";
import type {
  CandidateView,
  DeviceKind,
  DeviceView,
  ProjectKind,
  ProjectView,
  Scope,
} from "../types";
import { CONTAINER, serversFor } from "./devices";

export const NAME_REQUIRED = "이름을 입력하세요";
export const FOLDER_REQUIRED = "폴더를 입력하세요";

// 빈 글이면 null입니다. (서버의 Option 값)
export function orNull(text: string): string | null {
  const trimmed = text.trim();
  return trimmed === "" ? null : trimmed;
}

// ---- 프로젝트 ----

// 종류 칸의 값입니다. 빈 글은 "정하지 않음"입니다.
export type KindChoice = ProjectKind | "";

export type ProjectFormValues = {
  path: string;
  name: string;
  scope: Scope;
  kind: KindChoice;
  // 떠 있는 곳입니다. 빈 글은 "없음", 그 밖에는 "container"나 서버 이름입니다.
  deployed: string;
  // 기준 가지입니다. 빈 글은 "적지 않음"(원격의 기본 가지)입니다.
  base: string;
};

// 구분의 기본값은 회사입니다. 틀려도 결과가 밖으로 나가지 않는 쪽이기 때문입니다.
export const EMPTY_PROJECT_FORM: ProjectFormValues = {
  path: "",
  name: "",
  scope: "company",
  kind: "",
  deployed: "",
  base: "",
};

export type ProjectFormErrors = { path?: string };

export function projectErrors(values: ProjectFormValues): ProjectFormErrors {
  const errors: ProjectFormErrors = {};
  if (values.path.trim() === "") errors.path = FOLDER_REQUIRED;
  return errors;
}

// 이름·종류·기준 가지는 비었으면 보내지 않습니다. (이름은 서버가 폴더 이름으로 정합니다)
export function projectRequest(values: ProjectFormValues): AddProjectRequest {
  const request: AddProjectRequest = { path: values.path.trim(), scope: values.scope };
  const name = orNull(values.name);
  if (name !== null) request.name = name;
  if (values.kind !== "") request.kind = values.kind;
  if (values.deployed !== "") request.deployed = values.deployed;
  const base = orNull(values.base);
  if (base !== null) request.base = base;
  return request;
}

// 구분을 바꿨을 때의 떠 있는 곳입니다. 고른 서버가 새 구분의 선택지에 없으면 "없음"(빈 글)이 됩니다.
// 컨테이너는 구분과 상관없이 그대로입니다.
export function deployedAfterScope(
  deployed: string,
  devices: readonly DeviceView[],
  scope: Scope,
): string {
  if (deployed === "" || deployed === CONTAINER) return deployed;
  return serversFor(devices, scope).some((device) => device.name === deployed) ? deployed : "";
}

// 추천 후보를 그대로 등록하는 요청입니다. 원격이 여럿이라 고른 것이 있으면 그 이름을 함께 보냅니다.
export function candidateRequest(
  candidate: CandidateView,
  scope: Scope,
  remoteName?: string,
): AddProjectRequest {
  const request: AddProjectRequest = { path: candidate.path, scope };
  if (remoteName) request.remoteName = remoteName;
  return request;
}

export type ProjectEditValues = {
  name: string;
  scope: Scope;
  path: string;
  kind: KindChoice;
  deployed: string;
  base: string;
};

export type ProjectEditErrors = { name?: string; path?: string };

// 수정 양식의 처음 값입니다.
export function editValuesOf(project: ProjectView): ProjectEditValues {
  return {
    name: project.name,
    scope: project.scope,
    path: project.path ?? "",
    kind: project.kind ?? "",
    deployed: project.deployed ?? "",
    base: project.base ?? "",
  };
}

// 이름은 비울 수 없고, 폴더가 있던 프로젝트의 폴더를 비울 수도 없습니다. (서버에는 폴더를 지우는 길이 없습니다)
export function editErrors(project: ProjectView, values: ProjectEditValues): ProjectEditErrors {
  const errors: ProjectEditErrors = {};
  if (values.name.trim() === "") errors.name = NAME_REQUIRED;
  if (project.path !== undefined && values.path.trim() === "") errors.path = FOLDER_REQUIRED;
  return errors;
}

// 바뀐 칸만 담습니다. 종류를 지웠으면 kind는, 떠 있는 곳을 지웠으면 deployed는, 기준 가지를 지웠으면 base는 null입니다. 바뀐 것이 없으면 빈 본문입니다.
export function editRequest(project: ProjectView, values: ProjectEditValues): EditProjectRequest {
  const request: EditProjectRequest = {};
  const name = values.name.trim();
  if (name !== project.name) request.name = name;
  if (values.scope !== project.scope) request.scope = values.scope;
  const path = values.path.trim();
  if (path !== "" && path !== (project.path ?? "")) request.path = path;
  if (values.kind !== (project.kind ?? "")) request.kind = values.kind === "" ? null : values.kind;
  if (values.deployed !== (project.deployed ?? "")) {
    request.deployed = values.deployed === "" ? null : values.deployed;
  }
  const base = values.base.trim();
  if (base !== (project.base ?? "")) request.base = base === "" ? null : base;
  return request;
}

// ---- 장비 ----

export type DeviceFormValues = {
  name: string;
  kind: DeviceKind;
  scope: Scope;
  isThis: boolean;
  // ssh 별칭 칸의 글 그대로입니다. 보낼 때 앞뒤 빈칸을 다듬습니다.
  ssh: string;
};

// 구분의 기본값은 프로젝트와 같이 회사입니다.
export const EMPTY_DEVICE_FORM: DeviceFormValues = {
  name: "",
  kind: "pc",
  scope: "company",
  isThis: false,
  ssh: "",
};

export type DeviceFormErrors = { name?: string };

export function deviceErrors(values: DeviceFormValues): DeviceFormErrors {
  const errors: DeviceFormErrors = {};
  if (values.name.trim() === "") errors.name = NAME_REQUIRED;
  return errors;
}

// 이 장비 표시는 켰을 때만 보냅니다.
// ssh 별칭은 이 장비가 아니고 칸에 적었을 때만 보냅니다. (이 장비는 ssh 없이 읽어 서버가 별칭을 거절합니다)
export function deviceRequest(values: DeviceFormValues): AddDeviceRequest {
  const request: AddDeviceRequest = {
    name: values.name.trim(),
    kind: values.kind,
    scope: values.scope,
  };
  if (values.isThis) request.this = true;
  const ssh = orNull(values.ssh);
  if (!values.isThis && ssh !== null) request.ssh = ssh;
  return request;
}

// 수정 양식의 처음 값입니다.
export function deviceValuesOf(device: DeviceView): DeviceFormValues {
  return {
    name: device.name,
    kind: device.kind,
    scope: device.scope,
    isThis: device.isThis,
    ssh: device.ssh ?? "",
  };
}

// 바뀐 칸만 담습니다. 이 장비 표시는 새로 켰을 때만 this: true입니다. (이미 이 장비면 다시 보내지 않습니다)
// 비운 ssh 별칭은 null(지우기)입니다. 이 장비이거나 이 장비로 정하면 칸이 꺼져 있어 보내지 않습니다.
export function deviceEditRequest(device: DeviceView, values: DeviceFormValues): EditDeviceRequest {
  const request: EditDeviceRequest = {};
  const name = values.name.trim();
  if (name !== device.name) request.name = name;
  if (values.kind !== device.kind) request.kind = values.kind;
  if (values.scope !== device.scope) request.scope = values.scope;
  if (values.isThis && !device.isThis) request.this = true;
  if (!device.isThis && !values.isThis) {
    const ssh = values.ssh.trim();
    if (ssh !== (device.ssh ?? "")) request.ssh = ssh === "" ? null : ssh;
  }
  return request;
}

// ---- 이름표 ----

export function projectKindLabel(kind: ProjectKind | undefined): string {
  if (kind === "service") return "서비스";
  if (kind === "internal") return "내부";
  return "정하지 않음";
}
