// 장비 화면이 함께 쓰는 이름표와 계산입니다.
import type { ConfigResponse, DeviceKind, DeviceView, Scope } from "../types";

// 프로젝트가 컨테이너에 떠 있을 때 설정에 적는 값입니다. (장비 이름으로는 쓸 수 없습니다)
export const CONTAINER = "container";

// 설정 값 "container"를 화면에서 부르는 이름표입니다.
export const CONTAINER_LABEL = "클라우드 컨테이너";

export const DEVICE_KIND_LABEL: Record<DeviceKind, string> = { pc: "개발 PC", server: "서버" };

// 이 장비가 등록돼 있지 않을 때 보이는 안내입니다.
export const REGISTER_THIS_NOTE =
  "이 장비를 등록하세요. 등록해야 이 장비의 프로그램 결과가 보입니다";

// ssh 별칭이 없는 다른 장비는 읽지 않는다는 글입니다. 프로그램 화면의 그 장비 탭과 등록 화면의 모두 등록이 끝난 뒤 글이 함께 써서, 두 곳의 글이 따로 달라지지 않게 합니다.
export function noAliasNote(device: string): string {
  return `${device} 장비는 ssh 별칭이 없어 읽지 않습니다. 등록 화면의 장비 수정에서 ssh 별칭을 적으면 다음 점검부터 읽습니다.`;
}

// 적힌 ssh 별칭이 회사 서버의 것과 같은 개인 서버에는 떠 있는 것을 읽지 않는다는 글입니다. 프로그램 화면의 그 서버 탭 위에 한 줄로 보이고,
// 같은 별칭의 회사 서버 이름을 설정 차례대로 ", "로 이어 적습니다.
export function companyAliasNote(companies: readonly string[]): string {
  return `이 서버의 ssh 별칭이 회사 서버 ${companies.join(", ")}의 것과 같아 떠 있는 것은 읽지 않습니다. 프로그램만 읽습니다. 등록 화면의 장비 수정에서 ssh 별칭을 고치면 다음 점검부터 읽습니다.`;
}

// 이 장비로 정한 장비입니다. 없으면 null입니다.
export function thisDeviceOf(config: ConfigResponse | null): DeviceView | null {
  return config?.devices.find((device) => device.isThis) ?? null;
}

// 프로젝트가 떠 있는 곳의 이름표입니다. 없으면 null, "container"면 "클라우드 컨테이너", 그 밖에는 적힌 서버 이름입니다.
export function deployedLabel(deployed: string | undefined): string | null {
  if (deployed === undefined) return null;
  return deployed === CONTAINER ? CONTAINER_LABEL : deployed;
}

// 그 구분의 프로젝트가 떠 있는 곳으로 고를 수 있는 서버입니다. (종류가 서버이고 구분이 같은 장비)
export function serversFor(devices: readonly DeviceView[], scope: Scope): DeviceView[] {
  return devices.filter((device) => device.kind === "server" && device.scope === scope);
}

// 플러그인 화면에서 이 장비가 아닌 개발 PC의 탭에 보이는 안내입니다.
export const PENDING_DEVICE_NOTE =
  "다른 장비의 도구, Claude 플러그인, 마켓플레이스, 스킬은 아직 읽지 않습니다. 다른 장비는 프로그램만 읽습니다.";

// 프로그램·플러그인 화면의 탭 하나입니다. view는 그 탭이 보일 내용입니다.
//  - this: 이 장비, device: 다른 장비의 프로그램(프로그램 화면), register: 이 장비를 등록하라는 안내,
//    pending: 아직 읽지 않는 장비(플러그인 화면)
export type DeviceTab = {
  // "device:<이름>" | "unregistered"
  id: string;
  // 장비 이름 | "이 장비"
  label: string;
  view: "this" | "device" | "register" | "pending";
  // 그 탭의 장비입니다. 등록 안내 탭은 null입니다.
  device: DeviceView | null;
};

// 장비 하나의 탭입니다. id와 이름표는 장비 이름에서 옵니다.
function tabOf(device: DeviceView, view: DeviceTab["view"]): DeviceTab {
  return { id: `device:${device.name}`, label: device.name, view, device };
}

// 프로그램 화면의 탭 목록입니다.
// 1. 이 장비가 있으면 첫 탭이고, 없으면 "이 장비" 등록 안내 탭이 첫 탭입니다.
// 2. 나머지 장비는 설정 순서대로 "device"입니다.
export function programTabs(config: ConfigResponse): DeviceTab[] {
  const self = thisDeviceOf(config);
  return [
    self
      ? tabOf(self, "this")
      : { id: "unregistered", label: "이 장비", view: "register", device: null },
    ...config.devices.filter((device) => device !== self).map((device) => tabOf(device, "device")),
  ];
}

// 이 장비를 등록하지 않아 탭 없이 보일 때, 등록을 권하는 한 줄입니다.
export const REGISTER_FOR_TABS_NOTE = "이 장비를 등록하면 장비별 탭으로 보입니다";

// 플러그인 화면의 탭 목록입니다. 이 장비가 없으면(설정을 못 불러온 경우 포함) null이고, 탭 없이 보입니다.
// 이 장비는 종류와 상관없이 첫 탭("this")이고, 그 뒤에 이 장비가 아닌 개발 PC가 설정 순서대로 "pending"으로 옵니다.
// 서버 종류의 다른 장비는 이 화면의 탭으로 삼지 않습니다.
export function pluginTabs(config: ConfigResponse | null): DeviceTab[] | null {
  const self = thisDeviceOf(config);
  if (!self) return null;
  const others = (config?.devices ?? []).filter(
    (device) => device !== self && device.kind === "pc",
  );
  return [tabOf(self, "this"), ...others.map((device) => tabOf(device, "pending"))];
}
