import { describe, expect, it } from "vitest";
import { EMPTY_CONFIG } from "../test/fakeServer";
import { config, deviceView } from "../test/fixtures";
import type { DeviceView } from "../types";
import {
  CONTAINER,
  DEVICE_KIND_LABEL,
  REGISTER_FOR_TABS_NOTE,
  REGISTER_THIS_NOTE,
  companyAliasNote,
  deployedLabel,
  pluginTabs,
  programTabs,
  serversFor,
  thisDeviceOf,
} from "./devices";

describe("devices", () => {
  it("labels where a project is deployed", () => {
    expect(deployedLabel(undefined)).toBeNull();
    expect(deployedLabel("container")).toBe("클라우드 컨테이너");
    expect(deployedLabel("demo-home")).toBe("demo-home");
  });

  it("offers only servers of the same scope", () => {
    const devices = [
      deviceView({ name: "demo-mac", kind: "pc", scope: "company" }),
      deviceView({ name: "demo-home", kind: "server", scope: "personal" }),
      deviceView({ name: "demo-legacy", kind: "server", scope: "company" }),
    ];
    expect(serversFor(devices, "company").map((d) => d.name)).toEqual(["demo-legacy"]);
    expect(serversFor(devices, "personal").map((d) => d.name)).toEqual(["demo-home"]);
  });

  it("finds the device marked as this one, or null", () => {
    const mac = deviceView({ name: "demo-mac", isThis: true });
    const home = deviceView({ name: "demo-home", kind: "server", scope: "personal" });
    expect(thisDeviceOf(null)).toBeNull();
    expect(thisDeviceOf(EMPTY_CONFIG)).toBeNull();
    expect(thisDeviceOf({ ...EMPTY_CONFIG, devices: [home] })).toBeNull();
    expect(thisDeviceOf({ ...EMPTY_CONFIG, devices: [home, mac] })).toBe(mac);
  });

  it("keeps the fixed names and texts", () => {
    expect(CONTAINER).toBe("container");
    expect(DEVICE_KIND_LABEL).toEqual({ pc: "개발 PC", server: "서버" });
    expect(REGISTER_THIS_NOTE).toBe(
      "이 장비를 등록하세요. 등록해야 이 장비의 프로그램 결과가 보입니다",
    );
  });

  it("names the company servers that share the ssh alias, joined by a comma", () => {
    expect(companyAliasNote(["demo-legacy"])).toBe(
      "이 서버의 ssh 별칭이 회사 서버 demo-legacy의 것과 같아 떠 있는 것은 읽지 않습니다. 프로그램만 읽습니다. 등록 화면의 장비 수정에서 ssh 별칭을 고치면 다음 점검부터 읽습니다.",
    );
    expect(companyAliasNote(["demo-legacy", "demo-old"])).toBe(
      "이 서버의 ssh 별칭이 회사 서버 demo-legacy, demo-old의 것과 같아 떠 있는 것은 읽지 않습니다. 프로그램만 읽습니다. 등록 화면의 장비 수정에서 ssh 별칭을 고치면 다음 점검부터 읽습니다.",
    );
  });
});

describe("programTabs", () => {
  const mac = deviceView({ name: "demo-mac", kind: "pc", scope: "company", isThis: true });
  const mini = deviceView({ name: "demo-mini", kind: "pc", scope: "company" });
  const home = deviceView({ name: "demo-home", kind: "server", scope: "personal" });
  const home2 = deviceView({ name: "demo-home-2", kind: "server", scope: "personal" });
  const legacy = deviceView({ name: "demo-legacy", kind: "server", scope: "company" });
  const tabs = (devices: DeviceView[]) =>
    programTabs(config({ devices, thisDevice: devices.find((d) => d.isThis)?.name ?? null })).map(
      (t) => `${t.label}:${t.view}`,
    );

  it("starts with a register tab when this device is not marked", () => {
    expect(tabs([])).toEqual(["이 장비:register"]);
    expect(tabs([{ ...mac, isThis: false }])).toEqual(["이 장비:register", "demo-mac:device"]);
  });

  it("puts this device first and the rest in config order", () => {
    expect(tabs([mini, home, mac])).toEqual([
      "demo-mac:this",
      "demo-mini:device",
      "demo-home:device",
    ]);
  });

  it("gives every registered device one tab and adds no other tab", () => {
    expect(tabs([mac, home])).toEqual(["demo-mac:this", "demo-home:device"]);
    expect(tabs([mac, home, home2])).toEqual([
      "demo-mac:this",
      "demo-home:device",
      "demo-home-2:device",
    ]);
    expect(tabs([mac, legacy])).toEqual(["demo-mac:this", "demo-legacy:device"]);
    expect(tabs([])).toEqual(["이 장비:register"]);
    expect(tabs([{ ...home, isThis: true }])).toEqual(["demo-home:this"]);
    expect(tabs([{ ...mac, isThis: false }, home])).toEqual([
      "이 장비:register",
      "demo-mac:device",
      "demo-home:device",
    ]);
    const cfg = config({ devices: [mac, home], thisDevice: "demo-mac" });
    expect(programTabs(cfg).map((t) => t.device?.name ?? null)).toEqual(["demo-mac", "demo-home"]);
  });

  it("gives every tab a stable id", () => {
    const ids = (devices: DeviceView[]) => programTabs(config({ devices })).map((t) => t.id);
    expect(ids([mac, mini, home2])).toEqual([
      "device:demo-mac",
      "device:demo-mini",
      "device:demo-home-2",
    ]);
    expect(ids([])).toEqual(["unregistered"]);
    expect(ids([mac, home])).toEqual(["device:demo-mac", "device:demo-home"]);
  });
});

describe("pluginTabs", () => {
  const mac = deviceView({ name: "demo-mac", kind: "pc", scope: "company", isThis: true });
  const mini = deviceView({ name: "demo-mini", kind: "pc", scope: "company" });
  const home = deviceView({ name: "demo-home", kind: "server", scope: "personal" });
  const labels = (devices: DeviceView[]) =>
    pluginTabs(config({ devices, thisDevice: devices.find((d) => d.isThis)?.name ?? null }))?.map(
      (t) => `${t.label}:${t.view}`,
    ) ?? null;

  it("gives plugin tabs to this device and the other dev PCs only", () => {
    expect(labels([])).toBeNull();
    expect(labels([{ ...mac, isThis: false }])).toBeNull();
    expect(pluginTabs(null)).toBeNull();
    expect(labels([home, mini, mac])).toEqual(["demo-mac:this", "demo-mini:pending"]);
    // 이 장비가 서버여도 탭이 있습니다.
    expect(labels([{ ...home, isThis: true }, mini])).toEqual([
      "demo-home:this",
      "demo-mini:pending",
    ]);
  });

  it("gives every tab a stable id like the programs tabs", () => {
    expect(pluginTabs(config({ devices: [mac, mini] }))?.map((t) => t.id)).toEqual([
      "device:demo-mac",
      "device:demo-mini",
    ]);
  });

  it("keeps the note about registering for tabs", () => {
    expect(REGISTER_FOR_TABS_NOTE).toBe("이 장비를 등록하면 장비별 탭으로 보입니다");
  });
});
