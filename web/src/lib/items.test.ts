import { describe, expect, it } from "vitest";
import { KNOWN_SOURCES, itemCandidate, itemView } from "../test/fixtures";
import type { ItemView, KnownSourceView } from "../types";
import {
  GROUP_LABEL,
  ITEM_KIND_LABEL,
  SOURCE_HINT_EMPTY,
  SOURCE_HINT_UNKNOWN,
  candidateRequest,
  copyProgramRequest,
  groupCandidates,
  itemEditRequest,
  itemEditValuesOf,
  itemQuery,
  opinionLabel,
  opinionsRevertedText,
  programRequest,
  sourceHint,
  toolRequest,
} from "./items";
import { installText } from "./programs";

describe("item labels", () => {
  it("종류와 묶음의 이름표", () => {
    expect(ITEM_KIND_LABEL).toEqual({
      program: "프로그램",
      tool: "도구",
      "claude-plugin": "Claude 플러그인",
      marketplace: "마켓플레이스",
      skill: "스킬",
    });
    expect(GROUP_LABEL).toEqual({
      upgradable: "올릴 수 있음",
      noRemote: "원격이 없음",
      notTarget: "대상 아님",
    });
  });
});

describe("item requests", () => {
  it("후보를 종류에 맞는 요청으로 바꾼다", () => {
    // 도구는 폴더·구분·원격 이름이고 이름은 보내지 않습니다. (서버가 폴더 이름으로 정합니다)
    const tool = itemCandidate({ remoteName: "upstream" });
    expect(candidateRequest(tool, "personal")).toStrictEqual({
      kind: "tool",
      path: "~/tools/demo-kit",
      scope: "personal",
      remote: "upstream",
    });
    // 원격 이름이 없는 도구는 remote 칸이 없습니다.
    const local = itemCandidate({
      name: "demo-local",
      key: "~/tools/demo-local",
      path: "~/tools/demo-local",
      group: "noRemote",
      remoteName: null,
      remote: null,
    });
    expect(candidateRequest(local, "company")).toStrictEqual({
      kind: "tool",
      path: "~/tools/demo-local",
      scope: "company",
    });

    // 프로그램은 종류와 이름뿐입니다. 구분을 넘겨도 보내지 않습니다.
    const program = itemCandidate({
      kind: "program",
      name: "claude",
      key: "claude",
      scope: null,
      path: null,
      remoteName: null,
      remote: null,
    });
    expect(candidateRequest(program, undefined)).toStrictEqual({ kind: "program", name: "claude" });
    expect(candidateRequest(program, "company")).toStrictEqual({ kind: "program", name: "claude" });

    // 스킬은 종류·이름·구분입니다.
    const skill = itemCandidate({
      kind: "skill",
      name: "demo-skill",
      key: "demo-skill",
      path: null,
      remoteName: null,
      remote: null,
    });
    expect(candidateRequest(skill, "personal")).toStrictEqual({
      kind: "skill",
      name: "demo-skill",
      scope: "personal",
    });

    // 회사로 잠긴 후보는 무엇을 넘겨도 회사입니다.
    const locked = itemCandidate({
      kind: "claude-plugin",
      name: "demo-other@demo-market",
      key: "demo-other@demo-market",
      scopeLocked: true,
      path: null,
      remoteName: null,
      remote: null,
    });
    expect(candidateRequest(locked, "personal")).toStrictEqual({
      kind: "claude-plugin",
      name: "demo-other@demo-market",
      scope: "company",
    });
  });

  it("양식 값을 요청으로 바꾸고 빈 칸은 보내지 않는다", () => {
    expect(
      toolRequest({ path: " ~/tools/demo-kit ", name: " ", scope: "company", remote: "" }),
    ).toStrictEqual({ kind: "tool", path: "~/tools/demo-kit", scope: "company" });
    expect(
      toolRequest({
        path: "~/tools/demo-kit",
        name: " demo ",
        scope: "personal",
        remote: " upstream ",
      }),
    ).toStrictEqual({
      kind: "tool",
      path: "~/tools/demo-kit",
      name: "demo",
      scope: "personal",
      remote: "upstream",
    });
    expect(
      programRequest(
        { device: "demo-mac", name: " demo-tool ", command: "", source: " " },
        "demo-mac",
      ),
    ).toStrictEqual({
      kind: "program",
      name: "demo-tool",
    });
    expect(
      programRequest(
        {
          device: "demo-mac",
          name: "demo-tool",
          command: " demo ",
          source: " github:example/demo-tool ",
        },
        "demo-mac",
      ),
    ).toStrictEqual({
      kind: "program",
      name: "demo-tool",
      command: "demo",
      source: "github:example/demo-tool",
    });
  });

  it("주소의 쿼리에 @, /, 빈칸을 넣는다", () => {
    expect(itemQuery("claude-plugin", "a b@demo/market")).toBe(
      "?kind=claude-plugin&name=a%20b%40demo%2Fmarket",
    );
    expect(itemQuery("tool", "demo-tools")).toBe("?kind=tool&name=demo-tools");
  });

  it("장비가 정해진 항목만 쿼리에 device를 넣고, 이 장비가 아닌 장비를 고른 프로그램만 device를 보낸다", () => {
    expect(itemQuery("program", "node", "demo-mini")).toBe(
      "?device=demo-mini&kind=program&name=node",
    );
    expect(itemQuery("program", "node", null)).toBe("?kind=program&name=node");
    const values = { device: "demo-mini", name: "node", command: "", source: "" };
    expect(programRequest(values, "demo-mac")).toStrictEqual({
      kind: "program",
      name: "node",
      device: "demo-mini",
    });
    expect(programRequest({ ...values, device: "demo-mac" }, "demo-mac")).toStrictEqual({
      kind: "program",
      name: "node",
    });
    // 이 장비가 없으면 고른 장비를 늘 보냅니다.
    expect(programRequest(values, null)).toStrictEqual({
      kind: "program",
      name: "node",
      device: "demo-mini",
    });
  });
});

describe("item edit", () => {
  it("바뀐 칸만 보내고 비운 명령과 읽는 곳은 null로 보낸다", () => {
    // 프로그램: 명령과 읽는 곳만 보냅니다. 구분은 보내지 않습니다.
    const program = itemView({ command: "demo-cli", source: "npm:demo-cli" });
    const same = itemEditValuesOf(program);
    expect(same).toEqual({
      scope: "company",
      path: "",
      remote: "",
      command: "demo-cli",
      source: "npm:demo-cli",
    });
    expect(itemEditRequest(program, same)).toStrictEqual({});
    expect(itemEditRequest(program, { ...same, command: " " })).toStrictEqual({ command: null });
    expect(itemEditRequest(program, { ...same, source: "" })).toStrictEqual({ source: null });
    expect(
      itemEditRequest(program, { ...same, command: " demo ", source: "github:example/demo-cli" }),
    ).toStrictEqual({ command: "demo", source: "github:example/demo-cli" });
    expect(itemEditRequest(program, { ...same, scope: "personal" })).toStrictEqual({});
    // 적지 않았던 명령·읽는 곳을 그대로 비워 두면 보내지 않습니다.
    const bare = itemView();
    expect(itemEditRequest(bare, itemEditValuesOf(bare))).toStrictEqual({});

    // 도구: 구분·폴더·원격 이름만 보내고 명령·읽는 곳(null 포함)은 보내지 않습니다.
    const tool = itemView({
      kind: "tool",
      name: "demo-tools",
      scope: "personal",
      path: "~/tools/demo-tools",
      remote: "upstream",
    });
    const toolSame = itemEditValuesOf(tool);
    expect(toolSame).toEqual({
      scope: "personal",
      path: "~/tools/demo-tools",
      remote: "upstream",
      command: "",
      source: "",
    });
    expect(itemEditRequest(tool, toolSame)).toStrictEqual({});
    expect(
      itemEditRequest(tool, {
        ...toolSame,
        scope: "company",
        path: " ~/tools/other ",
        remote: " fork ",
      }),
    ).toStrictEqual({ scope: "company", path: "~/tools/other", remote: "fork" });
    expect(itemEditRequest(tool, { ...toolSame, command: "x", source: "y" })).toStrictEqual({});
    // 원격 이름을 비우면 origin입니다. 폴더는 비워도 보내지 않습니다.
    expect(itemEditRequest(tool, { ...toolSame, remote: " " })).toStrictEqual({ remote: "origin" });
    expect(itemEditRequest(tool, { ...toolSame, path: "" })).toStrictEqual({});
    const originTool = itemView({ kind: "tool", name: "demo-kit", scope: "company", path: "~/k" });
    const originSame = itemEditValuesOf(originTool);
    expect(itemEditRequest(originTool, { ...originSame, remote: "origin" })).toStrictEqual({});

    // 그 밖의 종류: 구분만 보냅니다. 회사로 잠긴 항목은 구분도 보내지 않습니다.
    const skill = itemView({ kind: "skill", name: "demo-skill", scope: "company" });
    expect(
      itemEditRequest(skill, { ...itemEditValuesOf(skill), scope: "personal", command: "x" }),
    ).toStrictEqual({ scope: "personal" });
    const locked = itemView({
      kind: "claude-plugin",
      name: "demo-plugin@demo-market",
      scope: "company",
      scopeLocked: true,
    });
    expect(
      itemEditRequest(locked, { ...itemEditValuesOf(locked), scope: "personal" }),
    ).toStrictEqual({});
  });
});

describe("sourceHint", () => {
  it("이름에 따라 비우면 어디서 읽는지 말한다", () => {
    expect(sourceHint("", KNOWN_SOURCES)).toBe(
      "비우면 이름으로 정해진 곳에서 최신을 읽습니다. 이름을 적으면 그곳이 여기에 보입니다.",
    );
    expect(sourceHint("   ", KNOWN_SOURCES)).toBe(SOURCE_HINT_EMPTY);
    expect(sourceHint("node", KNOWN_SOURCES)).toBe("비우면 최신을 endoflife:nodejs에서 읽습니다.");
    expect(sourceHint(" node ", KNOWN_SOURCES)).toBe(
      "비우면 최신을 endoflife:nodejs에서 읽습니다.",
    );
    expect(sourceHint("claude", KNOWN_SOURCES)).toBe(
      "비우면 설치 방법에 따라 읽는 곳이 다릅니다. Claude 설치 프로그램이면 github:anthropics/claude-code, 그 밖은 npm:@anthropic-ai/claude-code입니다.",
    );
    for (const name of ["git", "demo-tool", "Claude", "clau", "constructor", "toString"]) {
      expect(sourceHint(name, KNOWN_SOURCES)).toBe(
        "이 이름으로는 최신을 읽는 곳을 모릅니다. 비우면 깔린 버전만 보입니다.",
      );
    }
    expect(sourceHint("node", [])).toBe(SOURCE_HINT_UNKNOWN);
  });

  it("갈래가 여럿이면 표의 차례대로 잇고 설치 방법 이름은 프로그램 표의 글을 쓴다", () => {
    const known: KnownSourceView[] = [
      {
        name: "demo-cli",
        source: "endoflife:demo",
        byInstall: [
          { kind: "claude-native", source: "github:demo/a" },
          { kind: "npm-global", source: "npm:demo-b" },
        ],
      },
    ];
    const a = installText({ kind: "claude-native", detail: null });
    const b = installText({ kind: "npm-global", detail: null });
    expect(sourceHint("demo-cli", known)).toBe(
      `비우면 설치 방법에 따라 읽는 곳이 다릅니다. ${a}이면 github:demo/a, ${b}이면 npm:demo-b, 그 밖은 endoflife:demo입니다.`,
    );
  });

  it("설정 응답에 목록이 없으면 글을 내지 않는다", () => {
    // 이 화면보다 예전의 화면 서버는 설정 응답에 knownSources를 싣지 않습니다. 이름이 비어 있어도 글이 없습니다.
    expect(sourceHint("node", undefined)).toBeUndefined();
    expect(sourceHint("", undefined)).toBeUndefined();
  });
});

describe("candidate groups", () => {
  it("숨긴 후보는 켰을 때만 묶음에 넣는다", () => {
    const kit = itemCandidate();
    const hidden = itemCandidate({ name: "demo-old", key: "~/tools/demo-old", hidden: true });
    const local = itemCandidate({
      name: "demo-local",
      key: "~/tools/demo-local",
      group: "noRemote",
    });
    const own = itemCandidate({ kind: "skill", name: "demo-own-skill", group: "notTarget" });

    expect(groupCandidates([kit, hidden, local, own], false)).toEqual({
      upgradable: [kit],
      noRemote: [local],
      notTarget: [own],
    });
    // 켜면 숨긴 것도 제 묶음에, 받은 순서대로 들어갑니다.
    expect(groupCandidates([kit, hidden, local, own], true)).toEqual({
      upgradable: [kit, hidden],
      noRemote: [local],
      notTarget: [own],
    });
    // 후보가 없어도 세 묶음이 모두 있습니다.
    expect(groupCandidates([], true)).toEqual({ upgradable: [], noRemote: [], notTarget: [] });
  });
});

describe("opinion", () => {
  it("의견의 이름표와 돌린 수의 글", () => {
    const label = (overrides: Partial<ItemView>) =>
      opinionLabel(itemView({ device: "demo-mac", ...overrides }));
    expect([label({ update: "notify" }), label({ update: "allow" })]).toEqual([
      "봇에게 맡김",
      "올려도 됨",
    ]);
    expect([opinionsRevertedText(0), opinionsRevertedText(undefined)]).toEqual([null, null]);
    expect(opinionsRevertedText(2)).toBe(
      "올려도 됨이던 의견 2개가 꺼졌습니다. 다시 켜려면 그 항목에 보이는 명령을 터미널에서 치세요.",
    );
  });

  it("봇이 깔지 않는 장비와 장비가 없는 항목은 알리기만이고, 손대지 않음은 장비를 보지 않는다", () => {
    const label = (overrides: Partial<ItemView>) =>
      opinionLabel(itemView({ device: "demo-mac", ...overrides }));
    expect(label({ update: "notify", tellOnly: true })).toBe("알리기만");
    expect(label({ update: "notify", device: null })).toBe("알리기만");
    for (const place of [{}, { tellOnly: true }, { device: null }]) {
      expect(label({ update: "never", ...place })).toBe("손대지 않음");
      expect(label({ update: "allow", ...place })).toBe("올려도 됨");
    }
  });

  it("다른 장비에 모두 등록은 의견을 베끼지 않는다", () => {
    const command = "system-ops item edit program 'demo-cli' --device 'demo-mac' --update notify";
    const item = itemView({ device: "demo-mac", update: "allow", opinionCommand: command });
    expect(copyProgramRequest(item, "demo-mini")).toEqual({
      kind: "program",
      name: "demo-cli",
      device: "demo-mini",
    });
  });
});
