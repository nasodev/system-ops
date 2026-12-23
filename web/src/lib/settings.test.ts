import { describe, expect, it } from "vitest";
import { candidate, deviceView, projectView } from "../test/fixtures";
import {
  candidateRequest,
  deviceEditRequest,
  deviceErrors,
  deviceRequest,
  deviceValuesOf,
  editErrors,
  editRequest,
  editValuesOf,
  EMPTY_DEVICE_FORM,
  EMPTY_PROJECT_FORM,
  NAME_REQUIRED,
  projectErrors,
  projectKindLabel,
  projectRequest,
} from "./settings";

describe("project form", () => {
  it("asks for a folder and nothing else", () => {
    expect(projectErrors(EMPTY_PROJECT_FORM)).toEqual({ path: "폴더를 입력하세요" });
    expect(projectErrors({ ...EMPTY_PROJECT_FORM, path: " " })).toEqual({
      path: "폴더를 입력하세요",
    });
    expect(projectErrors({ ...EMPTY_PROJECT_FORM, path: "~/code/demo-blog" })).toEqual({});
  });

  it("defaults to company and leaves out the name and kind when they are empty", () => {
    expect(EMPTY_PROJECT_FORM.scope).toBe("company");
    expect(projectRequest({ ...EMPTY_PROJECT_FORM, path: " ~/code/demo-blog " })).toEqual({
      path: "~/code/demo-blog",
      scope: "company",
    });
    expect(
      projectRequest({
        path: "~/code/demo-blog",
        name: " blog ",
        scope: "personal",
        kind: "internal",
        deployed: "",
        base: "",
      }),
    ).toEqual({ path: "~/code/demo-blog", name: "blog", scope: "personal", kind: "internal" });
  });

  it("builds a candidate request with the remote name only when one was chosen", () => {
    const c = candidate({ path: "~/code/demo-notes" });
    expect(candidateRequest(c, "company")).toEqual({ path: "~/code/demo-notes", scope: "company" });
    expect(candidateRequest(c, "personal", "")).toEqual({
      path: "~/code/demo-notes",
      scope: "personal",
    });
    expect(candidateRequest(c, "personal", "upstream")).toEqual({
      path: "~/code/demo-notes",
      scope: "personal",
      remoteName: "upstream",
    });
  });
});

describe("project edit form", () => {
  const project = projectView({ kind: "service" });

  it("starts from the registered values", () => {
    expect(editValuesOf(project)).toEqual({
      name: "demo-blog",
      scope: "personal",
      path: "~/code/demo-blog",
      kind: "service",
      deployed: "",
      base: "",
    });
    expect(editValuesOf(projectView({ path: undefined, kind: undefined }))).toMatchObject({
      path: "",
      kind: "",
    });
  });

  it("sends only the changed fields, and null when the kind is cleared", () => {
    const same = editValuesOf(project);
    expect(editRequest(project, same)).toEqual({});
    expect(editRequest(project, { ...same, name: " demo-site ", scope: "company" })).toEqual({
      name: "demo-site",
      scope: "company",
    });
    expect(editRequest(project, { ...same, kind: "" })).toEqual({ kind: null });
    expect(editRequest(project, { ...same, kind: "internal", path: "~/code/other" })).toEqual({
      kind: "internal",
      path: "~/code/other",
    });
    // 종류가 없던 것을 그대로 두면 보내지 않습니다.
    const none = projectView({ kind: undefined });
    expect(editRequest(none, editValuesOf(none))).toEqual({});
  });

  it("does not let the name or an existing folder be emptied", () => {
    const same = editValuesOf(project);
    expect(editErrors(project, { ...same, name: " ", path: "" })).toEqual({
      name: "이름을 입력하세요",
      path: "폴더를 입력하세요",
    });
    // 폴더가 없던 프로젝트는 폴더를 비워 둬도 됩니다.
    const noFolder = projectView({ path: undefined });
    expect(editErrors(noFolder, editValuesOf(noFolder))).toEqual({});
  });
});

describe("kind label", () => {
  it("names the kinds", () => {
    expect(projectKindLabel("service")).toBe("서비스");
    expect(projectKindLabel("internal")).toBe("내부");
    expect(projectKindLabel(undefined)).toBe("정하지 않음");
  });
});

describe("device form", () => {
  it("starts as a company development PC that is not this device", () => {
    expect(EMPTY_DEVICE_FORM).toEqual({
      name: "",
      kind: "pc",
      scope: "company",
      isThis: false,
      ssh: "",
    });
  });

  it("requires a name", () => {
    expect(deviceErrors(EMPTY_DEVICE_FORM)).toEqual({ name: NAME_REQUIRED });
    expect(deviceErrors({ ...EMPTY_DEVICE_FORM, name: "  " })).toEqual({ name: NAME_REQUIRED });
    expect(deviceErrors({ ...EMPTY_DEVICE_FORM, name: "demo-mac" })).toEqual({});
  });

  it("sends this only when the box is checked", () => {
    const values = {
      name: " demo-mac ",
      kind: "pc",
      scope: "company",
      isThis: false,
      ssh: "",
    } as const;
    expect(deviceRequest(values)).toEqual({ name: "demo-mac", kind: "pc", scope: "company" });
    expect(deviceRequest({ ...values, isThis: true })).toEqual({
      name: "demo-mac",
      kind: "pc",
      scope: "company",
      this: true,
    });
  });

  it("sends this only when the mark is newly set", () => {
    const device = deviceView({ name: "demo-mac", isThis: false });
    const same = {
      name: "demo-mac",
      kind: "pc",
      scope: "company",
      isThis: false,
      ssh: "",
    } as const;
    expect(deviceEditRequest(device, same)).toEqual({});
    expect(deviceEditRequest(device, { ...same, isThis: true, scope: "personal" })).toEqual({
      scope: "personal",
      this: true,
    });
    expect(deviceEditRequest({ ...device, isThis: true }, { ...same, isThis: true })).toEqual({});
  });

  it("sends only the changed name and kind", () => {
    const device = deviceView({ name: "demo-mac" });
    const same = {
      name: "demo-mac",
      kind: "pc",
      scope: "company",
      isThis: false,
      ssh: "",
    } as const;
    expect(deviceEditRequest(device, { ...same, name: " demo-pc ", kind: "server" })).toEqual({
      name: "demo-pc",
      kind: "server",
    });
  });

  it("sends a trimmed ssh alias only when it is filled in and the box is off", () => {
    const values = {
      name: "demo-mini",
      kind: "pc",
      scope: "company",
      isThis: false,
      ssh: "",
    } as const;
    expect(deviceRequest(values)).toEqual({ name: "demo-mini", kind: "pc", scope: "company" });
    expect(deviceRequest({ ...values, ssh: "   " })).toEqual({
      name: "demo-mini",
      kind: "pc",
      scope: "company",
    });
    expect(deviceRequest({ ...values, ssh: " demo-mini " })).toEqual({
      name: "demo-mini",
      kind: "pc",
      scope: "company",
      ssh: "demo-mini",
    });
    // 이 장비로 정하면 칸이 꺼지므로 칸에 남은 글은 보내지 않습니다.
    expect(deviceRequest({ ...values, isThis: true, ssh: "demo-mini" })).toEqual({
      name: "demo-mini",
      kind: "pc",
      scope: "company",
      this: true,
    });
  });

  it("sends the changed ssh alias, null when it is cleared, and nothing for this device", () => {
    const mini = deviceView({ name: "demo-mini", ssh: "demo-mini" });
    const values = deviceValuesOf(mini);
    const server = deviceView({ name: "demo-server", kind: "server" });
    expect(values).toEqual({
      name: "demo-mini",
      kind: "pc",
      scope: "company",
      isThis: false,
      ssh: "demo-mini",
    });
    expect(deviceValuesOf(server).ssh).toBe("");

    expect(deviceEditRequest(mini, values)).toEqual({});
    expect(deviceEditRequest(mini, { ...values, ssh: " demo-mini " })).toEqual({});
    expect(deviceEditRequest(mini, { ...values, ssh: " demo-alias " })).toEqual({
      ssh: "demo-alias",
    });
    expect(deviceEditRequest(mini, { ...values, ssh: "" })).toEqual({ ssh: null });
    expect(deviceEditRequest(mini, { ...values, ssh: "   " })).toEqual({ ssh: null });
    // 별칭이 없던 장비는 칸이 빈 채면 보내지 않습니다.
    expect(deviceEditRequest(server, deviceValuesOf(server))).toEqual({});
    expect(deviceEditRequest(mini, { ...values, isThis: true, ssh: "" })).toEqual({ this: true });
    // 이미 이 장비면 칸이 꺼져 있습니다.
    expect(
      deviceEditRequest({ ...mini, isThis: true }, { ...values, isThis: true, ssh: "" }),
    ).toEqual({});
  });
});

describe("deployed", () => {
  const BASE = {
    path: "~/code/a",
    name: "",
    scope: "company",
    kind: "",
    deployed: "",
    base: "",
  } as const;
  const EDIT = {
    name: "demo-blog",
    scope: "personal",
    path: "~/code/demo-blog",
    kind: "",
    base: "",
  } as const;

  it("sends deployed on add, and null when an edit clears it", () => {
    expect(projectRequest({ ...BASE, deployed: "container" })).toEqual({
      path: "~/code/a",
      scope: "company",
      deployed: "container",
    });
    expect(projectRequest(BASE)).toEqual({ path: "~/code/a", scope: "company" });

    const project = projectView({ deployed: "demo-home" });
    expect(editRequest(project, { ...EDIT, deployed: "" })).toEqual({ deployed: null });
    expect(editRequest(project, { ...EDIT, deployed: "container" })).toEqual({
      deployed: "container",
    });
    expect(editRequest(project, { ...EDIT, deployed: "demo-home" })).toEqual({});
    expect(editRequest(projectView(), { ...EDIT, deployed: "" })).toEqual({});
  });

  it("starts the edit form with the deployed place, or empty", () => {
    expect(editValuesOf(projectView({ deployed: "container" })).deployed).toBe("container");
    expect(editValuesOf(projectView()).deployed).toBe("");
    expect(EMPTY_PROJECT_FORM.deployed).toBe("");
  });
});

describe("base branch", () => {
  const BASE = {
    path: "~/code/a",
    name: "",
    scope: "company",
    kind: "",
    deployed: "",
    base: "",
  } as const;

  it("sends the base on add, and null when an edit clears it", () => {
    expect(projectRequest({ ...BASE, base: " release " })).toEqual({
      path: "~/code/a",
      scope: "company",
      base: "release",
    });
    // 비었거나 공백뿐이면 칸이 없다.
    expect(projectRequest(BASE)).toEqual({ path: "~/code/a", scope: "company" });
    expect(projectRequest({ ...BASE, base: "  " })).toEqual({ path: "~/code/a", scope: "company" });

    const project = projectView({ base: "release" });
    const same = editValuesOf(project);
    expect(same.base).toBe("release");
    expect(editValuesOf(projectView()).base).toBe("");
    // 바뀌지 않았으면 칸이 없다.
    expect(editRequest(project, same)).toEqual({});
    expect(editRequest(project, { ...same, base: " release " })).toEqual({});
    expect(editRequest(project, { ...same, base: "" })).toEqual({ base: null });
    expect(editRequest(project, { ...same, base: " main " })).toEqual({ base: "main" });
    // 적지 않았던 것을 그대로 비워 두면 보내지 않고, 새로 적으면 보낸다.
    expect(editRequest(projectView(), editValuesOf(projectView()))).toEqual({});
    expect(editRequest(projectView(), { ...editValuesOf(projectView()), base: "main" })).toEqual({
      base: "main",
    });
  });
});
