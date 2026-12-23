import { describe, expect, it } from "vitest";
import { finding, itemView, plugin, report } from "../test/fixtures";
import type { PluginStatus, ReportsResponse } from "../types";
import { kindLabel, pluginFindings, uncheckedItems } from "./plugins";

// 플러그인 메뉴의 결과입니다. 결과 이름은 `plugin.<규칙>:<장비>/<가리킴>`이고 host 칸이 장비, project 칸이 가리킴입니다.
function itemFinding(rule: string, item: string, device = "demo-mac") {
  return finding({
    id: `plugin.${rule}:${device}/${item}`,
    menu: "plugin",
    category: "version",
    project: item,
    host: device,
  });
}

describe("kindLabel", () => {
  it("항목 종류의 화면 이름을 돌려준다", () => {
    expect(kindLabel("tool")).toBe("도구");
    expect(kindLabel("claude-plugin")).toBe("Claude 플러그인");
    expect(kindLabel("marketplace")).toBe("마켓플레이스");
    expect(kindLabel("skill")).toBe("스킬");
  });
});

describe("pluginFindings", () => {
  it("가리킴(종류/이름)이 그 줄과 같은 plugin.* 결과만 고른다", () => {
    const row = plugin({ name: "demo@demo-market", kind: "claude-plugin" });
    const findings = [
      itemFinding("behind", "claude-plugin/demo@demo-market"),
      // 이름만 같은 옛 꼴의 결과와, plugin.*이 아닌 결과는 붙지 않습니다.
      finding({
        id: "plugin.behind:demo@demo-market",
        menu: "plugin",
        project: "demo@demo-market",
      }),
      finding({ id: "vuln.package:x", project: "claude-plugin/demo@demo-market" }),
    ];
    expect(pluginFindings(findings, row).map((f) => f.id)).toEqual([
      "plugin.behind:demo-mac/claude-plugin/demo@demo-market",
    ]);
  });

  it("이름이 같은 도구와 마켓플레이스의 결과가 서로의 줄에 붙지 않는다", () => {
    const tool = plugin({ name: "same", kind: "tool" });
    const market = plugin({ name: "same", kind: "marketplace" });
    const findings = [itemFinding("dirty", "tool/same"), itemFinding("behind", "marketplace/same")];
    expect(pluginFindings(findings, tool).map((f) => f.id)).toEqual([
      "plugin.dirty:demo-mac/tool/same",
    ]);
    expect(pluginFindings(findings, market).map((f) => f.id)).toEqual([
      "plugin.behind:demo-mac/marketplace/same",
    ]);
  });

  it("가리킴이 같아도 장비가 다른 줄의 결과는 붙지 않는다", () => {
    const mac = plugin({ name: "demo-tools", kind: "tool" });
    const mini = plugin({ name: "demo-tools", kind: "tool", device: "demo-mini" });
    const findings = [
      itemFinding("behind", "tool/demo-tools"),
      itemFinding("dirty", "tool/demo-tools", "demo-mini"),
    ];
    expect(pluginFindings(findings, mac).map((f) => f.id)).toEqual([
      "plugin.behind:demo-mac/tool/demo-tools",
    ]);
    expect(pluginFindings(findings, mini).map((f) => f.id)).toEqual([
      "plugin.dirty:demo-mini/tool/demo-tools",
    ]);
  });
});

describe("uncheckedItems", () => {
  function reportsWith(personal: PluginStatus[], local: PluginStatus[]): ReportsResponse {
    return {
      personal: report("personal", { plugins: personal }),
      local: report("local", { plugins: local }),
      errors: [],
    };
  }

  it("그 항목의 구분인 보고서에 종류와 이름이 같은 줄이 있어야 점검한 것이다", () => {
    const mine = itemView({
      kind: "tool",
      name: "demo-mine",
      scope: "personal",
      device: "demo-mac",
    });
    const ours = itemView({
      kind: "tool",
      name: "demo-ours",
      scope: "company",
      device: "demo-mac",
    });
    // 줄이 제 구분의 보고서에 있으면 점검한 것입니다.
    const own = reportsWith(
      [plugin({ name: "demo-mine" })],
      [plugin({ name: "demo-ours", scope: "company" })],
    );
    expect(uncheckedItems([mine, ours], own)).toEqual([]);
    // 줄이 다른 구분의 보고서에만 있으면(손으로 구분을 고친 뒤 아직 점검하지 않음) 점검하지 않은 것입니다.
    const swapped = reportsWith(
      [plugin({ name: "demo-ours" })],
      [plugin({ name: "demo-mine", scope: "company" })],
    );
    expect(uncheckedItems([mine, ours], swapped)).toEqual([mine, ours]);
    // 이름이 같아도 종류가 다르면 그 항목의 줄이 아닙니다.
    const otherKind = reportsWith([plugin({ name: "demo-mine", kind: "skill" })], []);
    expect(uncheckedItems([mine], otherKind)).toEqual([mine]);
  });

  it("counts an item as unchecked only without a row of its own device", () => {
    const mine = itemView({
      kind: "tool",
      name: "demo-mine",
      scope: "personal",
      device: "demo-mac",
    });
    // 종류와 이름이 같아도 다른 장비의 줄은 그 항목의 줄이 아닙니다.
    const elsewhere = reportsWith([plugin({ name: "demo-mine", device: "demo-mini" })], []);
    expect(uncheckedItems([mine], elsewhere)).toEqual([mine]);
    const own = reportsWith([plugin({ name: "demo-mine", device: "demo-mac" })], []);
    expect(uncheckedItems([mine], own)).toEqual([]);
  });
});
