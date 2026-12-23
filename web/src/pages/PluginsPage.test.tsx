import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { NO_REPORTS_MESSAGE } from "../components/EmptyState";
import { REGISTER_FOR_TABS_NOTE } from "../lib/devices";
import { config, deviceView, finding, itemView, plugin, report } from "../test/fixtures";
import type { ConfigResponse, DeviceView, Finding, PluginStatus, ReportsResponse } from "../types";
import { PluginsPage } from "./PluginsPage";

// 없어진 동기화 확인 단추 옆에 있던 안내입니다. 다시 나오지 않는지 봅니다.
const OLD_SYNC_NOTE = "다른 장비(예: 맥미니)에 접속해 맞춰 봅니다. 누를 때만 접속합니다.";

// 이 장비(demo-mac)의 도구 줄의 결과입니다. 결과 이름은 `plugin.<규칙>:demo-mac/tool/<이름>`이고 host 칸이 장비,
// project 칸이 가리킴(`tool/<이름>`)입니다.
function pluginFinding(rule: string, name: string, overrides: Partial<Finding> = {}): Finding {
  return finding({
    id: `plugin.${rule}:demo-mac/tool/${name}`,
    menu: "plugin",
    category: "version",
    project: `tool/${name}`,
    host: "demo-mac",
    severity: "low",
    ...overrides,
  });
}

function reportsWith(
  personal: { plugins: PluginStatus[]; findings?: Finding[] } | null,
  local: { plugins: PluginStatus[]; findings?: Finding[] } | null = null,
): ReportsResponse {
  return {
    personal: personal && report("personal", personal),
    local: local && report("local", local),
    errors: [],
  };
}

const MAC = deviceView({ name: "demo-mac", kind: "pc", scope: "company", isThis: true });
const MINI = deviceView({ name: "demo-mini", kind: "pc", scope: "company" });
const HOME = deviceView({ name: "demo-home", kind: "server", scope: "personal" });

function configOf(...devices: DeviceView[]): ConfigResponse {
  return config({ devices, thisDevice: devices.find((d) => d.isThis)?.name ?? null });
}

// 기본은 이 장비 하나만 등록한 설정입니다. (탭이 하나 있습니다)
function renderPage(
  reports: ReportsResponse | null,
  options: {
    error?: string | null;
    config?: ConfigResponse | null;
  } = {},
) {
  return render(
    <PluginsPage
      reports={reports}
      config={options.config === undefined ? configOf(MAC) : options.config}
      error={options.error ?? null}
    />,
  );
}

function rowOf(name: string): HTMLElement {
  return screen.getByRole("row", { name: new RegExp(`^${name}\\b`) });
}

describe("PluginsPage", () => {
  it("shows_upstream_labels", () => {
    renderPage(
      reportsWith({
        plugins: [
          plugin({ name: "p-ok", upstream: "up-to-date" }),
          plugin({ name: "p-behind", upstream: "behind" }),
          plugin({ name: "p-ahead", upstream: "ahead" }),
          plugin({ name: "p-diverged", upstream: "diverged" }),
          plugin({ name: "p-unknown", upstream: "unknown" }),
          plugin({ name: "p-skipped", upstream: "not-checked" }),
        ],
      }),
    );
    const cell = (name: string) => within(rowOf(name));
    expect(cell("p-ok").getByText("최신")).toBeInTheDocument();
    expect(cell("p-behind").getByText("뒤처짐")).toBeInTheDocument();
    expect(cell("p-ahead").getByText("안 올린 커밋")).toBeInTheDocument();
    expect(cell("p-diverged").getByText("갈라짐")).toBeInTheDocument();
    expect(cell("p-unknown").getByText("알 수 없음")).toBeInTheDocument();
    // "확인 안 함"은 원본 칸에만 있습니다. (다른 장비 칸은 없어졌습니다)
    expect(cell("p-skipped").getByText("확인 안 함")).toBeInTheDocument();
    expect(cell("p-ok").queryByText("확인 안 함")).not.toBeInTheDocument();
  });

  it("shows the columns, kind labels, installed and latest versions and changes", () => {
    renderPage(
      reportsWith({
        plugins: [
          plugin({ name: "p-tool", kind: "tool", version: "1.2.0", latest: "1.3.0", dirty: 2 }),
          plugin({
            name: "p-market",
            kind: "marketplace",
            version: null,
            head: "0123456789abcdef",
            latest: null,
          }),
          plugin({ name: "p-claude", kind: "claude-plugin" }),
          plugin({ name: "p-skill", kind: "skill" }),
        ],
      }),
    );
    expect(screen.getAllByRole("columnheader").map((h) => h.textContent)).toEqual([
      "이름",
      "종류",
      "설치",
      "최신",
      "원본",
      "변경",
    ]);
    expect(within(rowOf("p-tool")).getByText("도구")).toBeInTheDocument();
    expect(within(rowOf("p-tool")).getByText("1.3.0")).toBeInTheDocument();
    expect(within(rowOf("p-tool")).getByText("2개")).toBeInTheDocument();
    expect(within(rowOf("p-market")).getByText("마켓플레이스")).toBeInTheDocument();
    // 버전이 없으면 커밋 앞 7자리를 보입니다.
    expect(within(rowOf("p-market")).getByText("0123456")).toBeInTheDocument();
    expect(within(rowOf("p-claude")).getByText("Claude 플러그인")).toBeInTheDocument();
    expect(within(rowOf("p-skill")).getByText("스킬")).toBeInTheDocument();
  });

  it("shows_not_found_in_red", () => {
    renderPage(
      reportsWith({
        plugins: [
          plugin({ name: "p-gone", found: false, version: null, head: null, latest: null }),
        ],
      }),
    );
    const note = within(rowOf("p-gone")).getByText("찾을 수 없음");
    expect(note).toHaveClass("text-sev-urgent");
  });

  it("shows_plugin_findings_as_small_badges_from_the_matching_scope", () => {
    renderPage(
      reportsWith(
        {
          plugins: [plugin({ name: "same-name" })],
          findings: [pluginFinding("behind", "same-name", { title: "원본에 새 버전이 있음" })],
        },
        {
          plugins: [plugin({ name: "same-name", scope: "company" })],
          findings: [
            pluginFinding("dirty", "same-name", {
              scope: "company",
              title: "커밋하지 않은 변경이 있음",
            }),
          ],
        },
      ),
    );
    const personal = within(screen.getByRole("region", { name: "개인" }));
    expect(personal.getByText("원본에 새 버전이 있음")).toBeInTheDocument();
    expect(personal.queryByText("커밋하지 않은 변경이 있음")).not.toBeInTheDocument();
    const company = within(screen.getByRole("region", { name: /회사/ }));
    expect(company.getByText("커밋하지 않은 변경이 있음")).toBeInTheDocument();
    expect(company.queryByText("원본에 새 버전이 있음")).not.toBeInTheDocument();
  });

  it("company_plugins_section_is_tinted", () => {
    renderPage(
      reportsWith(
        { plugins: [plugin({ name: "mine" })] },
        { plugins: [plugin({ name: "ours", scope: "company" })] },
      ),
    );
    const personal = screen.getByRole("region", { name: "개인" });
    const company = screen.getByRole("region", { name: "회사 🔒" });
    expect(company).toHaveClass("border-company/45", "bg-company/8");
    expect(personal).not.toHaveClass("border-company/45");
    expect(within(company).getByText("ours")).toBeInTheDocument();
    expect(within(personal).getByText("mine")).toBeInTheDocument();
  });

  it("explains an empty section and a missing report", () => {
    renderPage(reportsWith({ plugins: [] }, null));
    const personal = within(screen.getByRole("region", { name: "개인" }));
    expect(personal.getByText("등록한 항목이 없습니다")).toBeInTheDocument();
    const company = within(screen.getByRole("region", { name: "회사 🔒" }));
    expect(company.getByText(NO_REPORTS_MESSAGE)).toBeInTheDocument();
  });

  it("등록한 항목이 없으면 그렇게 알리고 등록 화면으로 가는 길을 보인다", () => {
    const view = renderPage(reportsWith({ plugins: [] }, { plugins: [] }));
    for (const name of ["개인", "회사 🔒"]) {
      const region = within(screen.getByRole("region", { name }));
      expect(region.getByText("등록한 항목이 없습니다")).toBeInTheDocument();
    }
    const link = screen.getByRole("link", { name: "등록 화면으로" });
    expect(link).toHaveAttribute("href", "#settings");
    // 길은 두 구역 위에 있습니다.
    const personal = screen.getByRole("region", { name: "개인" });
    expect(link.compareDocumentPosition(personal) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(personal).queryByRole("link")).not.toBeInTheDocument();
    view.unmount();

    // 한 줄이라도 있으면 그 길은 보이지 않습니다. 빈 구역의 글은 같습니다.
    renderPage(
      reportsWith({ plugins: [] }, { plugins: [plugin({ name: "ours", scope: "company" })] }),
    );
    expect(screen.queryByRole("link", { name: "등록 화면으로" })).not.toBeInTheDocument();
    expect(
      within(screen.getByRole("region", { name: "개인" })).getByText("등록한 항목이 없습니다"),
    ).toBeInTheDocument();
  });

  it("등록한 항목을 아직 점검하지 않았으면 등록이 없다고 하지 않고 두 구역 위에 점검하라고 알린다", () => {
    // 개인 도구와 회사 스킬을 등록했지만 두 보고서 모두 줄이 없습니다. 프로그램 항목은 세지 않습니다.
    const cfg = config({
      devices: [MAC],
      thisDevice: "demo-mac",
      items: [
        itemView({ kind: "tool", name: "demo-tools", scope: "personal", device: "demo-mac" }),
        itemView({ kind: "skill", name: "demo-skill", scope: "company", device: "demo-mac" }),
        itemView({ kind: "program", name: "demo-cli", device: "demo-mac" }),
      ],
    });
    renderPage(reportsWith({ plugins: [] }, { plugins: [] }), { config: cfg });
    const line = screen.getByText(
      '등록한 항목 2개를 아직 점검하지 않았습니다. 위의 "지금 점검"을 누르세요',
    );
    const personal = screen.getByRole("region", { name: "개인" });
    expect(line.compareDocumentPosition(personal) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    // 두 구역 모두 그 구분으로 등록한 항목이 있어, 비어 있어도 아직 점검하지 않았다고 합니다.
    for (const name of ["개인", "회사 🔒"]) {
      const region = within(screen.getByRole("region", { name }));
      expect(region.getByText("아직 점검하지 않았습니다")).toBeInTheDocument();
    }
    expect(screen.queryByText("등록한 항목이 없습니다")).not.toBeInTheDocument();
    expect(screen.queryByText(/등록한 것만 점검합니다/)).not.toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "등록 화면으로" })).not.toBeInTheDocument();
  });

  it("줄이 있어도 새로 등록한 항목에 줄이 없으면 두 구역 위에 점검하라고 알린다", () => {
    // 개인 도구 demo-tools는 줄이 있습니다. 새로 등록한 같은 이름의 스킬은 종류가 달라 줄이 없는 것입니다.
    const cfg = config({
      devices: [MAC],
      thisDevice: "demo-mac",
      items: [
        itemView({ kind: "tool", name: "demo-tools", scope: "personal", device: "demo-mac" }),
        itemView({ kind: "skill", name: "demo-tools", scope: "personal", device: "demo-mac" }),
      ],
    });
    renderPage(
      reportsWith({ plugins: [plugin({ name: "demo-tools", kind: "tool" })] }, { plugins: [] }),
      { config: cfg },
    );
    const line = screen.getByText(
      '등록한 항목 1개를 아직 점검하지 않았습니다. 위의 "지금 점검"을 누르세요',
    );
    const personal = screen.getByRole("region", { name: "개인" });
    expect(line.compareDocumentPosition(personal) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(personal).getByText("demo-tools")).toBeVisible();
    // 회사로 등록한 항목은 없으니 회사 구역은 그대로 등록한 항목이 없다고 합니다.
    const company = within(screen.getByRole("region", { name: "회사 🔒" }));
    expect(company.getByText("등록한 항목이 없습니다")).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "등록 화면으로" })).not.toBeInTheDocument();
  });

  it("항목의 줄이 다른 구분의 보고서에만 있으면 아직 점검하지 않은 것으로 센다", () => {
    // 회사 도구의 줄이 개인 보고서에만 있습니다. (설정에서 구분을 손으로 고친 뒤 아직 점검하지 않았습니다)
    const company = config({
      devices: [MAC],
      thisDevice: "demo-mac",
      items: [itemView({ kind: "tool", name: "demo-tools", scope: "company", device: "demo-mac" })],
    });
    const view = renderPage(
      reportsWith({ plugins: [plugin({ name: "demo-tools", kind: "tool" })] }, { plugins: [] }),
      { config: company },
    );
    expect(
      screen.getByText('등록한 항목 1개를 아직 점검하지 않았습니다. 위의 "지금 점검"을 누르세요'),
    ).toBeInTheDocument();
    // 지난 줄은 그것이 든 구역에 그대로 보이고, 항목의 구역은 등록이 없다고 하지 않습니다.
    expect(
      within(screen.getByRole("region", { name: "개인" })).getByText("demo-tools"),
    ).toBeVisible();
    const companySection = within(screen.getByRole("region", { name: "회사 🔒" }));
    expect(companySection.getByText("아직 점검하지 않았습니다")).toBeInTheDocument();
    expect(companySection.queryByText("등록한 항목이 없습니다")).not.toBeInTheDocument();
    view.unmount();

    // 거꾸로, 개인 스킬의 줄이 회사 보고서에만 있어도 같습니다.
    const personal = config({
      devices: [MAC],
      thisDevice: "demo-mac",
      items: [
        itemView({ kind: "skill", name: "demo-skill", scope: "personal", device: "demo-mac" }),
      ],
    });
    renderPage(
      reportsWith(
        { plugins: [] },
        { plugins: [plugin({ name: "demo-skill", kind: "skill", scope: "company" })] },
      ),
      { config: personal },
    );
    expect(
      screen.getByText('등록한 항목 1개를 아직 점검하지 않았습니다. 위의 "지금 점검"을 누르세요'),
    ).toBeInTheDocument();
    const personalSection = within(screen.getByRole("region", { name: "개인" }));
    expect(personalSection.getByText("아직 점검하지 않았습니다")).toBeInTheDocument();
    expect(personalSection.queryByText("등록한 항목이 없습니다")).not.toBeInTheDocument();
  });

  it("Claude 점검이 꺼져 있으면 Claude 항목은 아직 점검하지 않은 것으로 세지 않고 따로 알린다", () => {
    // 줄이 없는 개인 Claude 플러그인과 개인 도구를 등록했습니다.
    const items = [
      itemView({
        kind: "claude-plugin",
        name: "demo-plugin@demo-market",
        scope: "personal",
        device: "demo-mac",
      }),
      itemView({ kind: "tool", name: "demo-tools", scope: "personal", device: "demo-mac" }),
    ];
    const empty = reportsWith({ plugins: [] }, { plugins: [] });
    const off = config({ devices: [MAC], thisDevice: "demo-mac", items, claudeEnabled: false });
    const view = renderPage(empty, { config: off });
    // 아직 점검하지 않은 것은 도구 하나이고, Claude 플러그인 하나는 점검하지 않는다고 알립니다.
    expect(
      screen.getByText('등록한 항목 1개를 아직 점검하지 않았습니다. 위의 "지금 점검"을 누르세요'),
    ).toBeInTheDocument();
    expect(
      screen.getByText(
        "Claude 점검이 꺼져 있어 Claude 플러그인·마켓플레이스 1개는 점검하지 않습니다",
      ),
    ).toBeInTheDocument();
    const personal = within(screen.getByRole("region", { name: "개인" }));
    expect(personal.getByText("아직 점검하지 않았습니다")).toBeInTheDocument();
    const company = within(screen.getByRole("region", { name: "회사 🔒" }));
    expect(company.getByText("등록한 항목이 없습니다")).toBeInTheDocument();
    view.unmount();

    // Claude 점검이 켜져 있으면(기본) Claude 플러그인도 아직 점검하지 않은 것으로 셉니다.
    renderPage(empty, { config: { ...off, claudeEnabled: true } });
    expect(
      screen.getByText('등록한 항목 2개를 아직 점검하지 않았습니다. 위의 "지금 점검"을 누르세요'),
    ).toBeInTheDocument();
    expect(screen.queryByText(/Claude 점검이 꺼져 있어/)).not.toBeInTheDocument();
  });

  it("Claude 점검이 꺼져 있고 Claude 항목만 등록했으면 점검하는 항목이 없다고 한다", () => {
    const cfg = config({
      devices: [MAC],
      thisDevice: "demo-mac",
      items: [
        itemView({
          kind: "claude-plugin",
          name: "demo-plugin@demo-market",
          scope: "personal",
          device: "demo-mac",
        }),
      ],
      claudeEnabled: false,
    });
    renderPage(reportsWith({ plugins: [] }, { plugins: [] }), { config: cfg });
    expect(screen.queryByText(/아직 점검하지 않았습니다/)).not.toBeInTheDocument();
    expect(
      screen.getByText(
        "Claude 점검이 꺼져 있어 Claude 플러그인·마켓플레이스 1개는 점검하지 않습니다",
      ),
    ).toBeInTheDocument();
    const personal = within(screen.getByRole("region", { name: "개인" }));
    expect(personal.getByText("점검하는 항목이 없습니다")).toBeInTheDocument();
    expect(personal.queryByText("등록한 항목이 없습니다")).not.toBeInTheDocument();
    const company = within(screen.getByRole("region", { name: "회사 🔒" }));
    expect(company.getByText("등록한 항목이 없습니다")).toBeInTheDocument();
    expect(screen.queryByRole("link", { name: "등록 화면으로" })).not.toBeInTheDocument();
  });

  it("회사 항목은 줄이 회사 보고서에 있으면 점검한 것이고, 없으면 아직 점검하지 않은 것이다", () => {
    const ours = itemView({
      kind: "tool",
      name: "demo-ours",
      scope: "company",
      device: "demo-mac",
    });
    const fresh = itemView({
      kind: "skill",
      name: "demo-new",
      scope: "company",
      device: "demo-mac",
    });
    const reports = reportsWith(
      { plugins: [] },
      { plugins: [plugin({ name: "demo-ours", kind: "tool", scope: "company" })] },
    );
    const cfg = config({ devices: [MAC], thisDevice: "demo-mac", items: [ours, fresh] });
    const view = renderPage(reports, { config: cfg });
    // 줄이 회사 보고서에 있는 도구는 세지 않고, 줄이 없는 스킬 하나만 셉니다.
    expect(
      screen.getByText('등록한 항목 1개를 아직 점검하지 않았습니다. 위의 "지금 점검"을 누르세요'),
    ).toBeInTheDocument();
    expect(
      within(screen.getByRole("region", { name: "회사 🔒" })).getByText("demo-ours"),
    ).toBeVisible();
    view.unmount();

    // 회사 항목의 줄이 모두 회사 보고서에 있으면 점검하라는 글이 없습니다.
    renderPage(reports, { config: { ...cfg, items: [ours] } });
    expect(screen.queryByText(/아직 점검하지 않았습니다/)).not.toBeInTheDocument();
    expect(
      within(screen.getByRole("region", { name: "회사 🔒" })).getByText("demo-ours"),
    ).toBeVisible();
  });

  it("Claude 점검이 꺼져 있으면 마켓플레이스도 Claude 알림에 세고 점검하라는 글에는 세지 않는다", () => {
    const cfg = config({
      devices: [MAC],
      thisDevice: "demo-mac",
      items: [
        itemView({
          kind: "marketplace",
          name: "demo-market",
          scope: "personal",
          device: "demo-mac",
        }),
        itemView({
          kind: "claude-plugin",
          name: "demo-plugin@demo-market",
          scope: "personal",
          device: "demo-mac",
        }),
        itemView({ kind: "tool", name: "demo-tools", scope: "personal", device: "demo-mac" }),
      ],
      claudeEnabled: false,
    });
    renderPage(reportsWith({ plugins: [] }, { plugins: [] }), { config: cfg });
    // 아직 점검하지 않은 것은 도구 하나이고, 마켓플레이스와 Claude 플러그인 둘은 점검하지 않는다고 알립니다.
    expect(
      screen.getByText('등록한 항목 1개를 아직 점검하지 않았습니다. 위의 "지금 점검"을 누르세요'),
    ).toBeInTheDocument();
    expect(
      screen.getByText(
        "Claude 점검이 꺼져 있어 Claude 플러그인·마켓플레이스 2개는 점검하지 않습니다",
      ),
    ).toBeInTheDocument();
  });

  it("has no 동기화 확인 button, no note for it and no 다른 장비 column", () => {
    renderPage(reportsWith({ plugins: [plugin()] }, { plugins: [plugin({ scope: "company" })] }));
    expect(screen.queryByRole("button", { name: /동기화 확인/ })).not.toBeInTheDocument();
    expect(screen.queryByText(OLD_SYNC_NOTE)).not.toBeInTheDocument();
    expect(screen.queryByText(/동기화/)).not.toBeInTheDocument();
    expect(screen.queryByRole("columnheader", { name: "다른 장비" })).not.toBeInTheDocument();
    expect(screen.queryByText("다른 장비")).not.toBeInTheDocument();
  });

  it("shows the empty state without reports, but not under a load error", () => {
    const first = renderPage({ personal: null, local: null, errors: [] });
    expect(screen.getByText(NO_REPORTS_MESSAGE)).toBeInTheDocument();
    first.unmount();

    const second = renderPage({ personal: null, local: null, errors: [] }, { error: "서버 오류" });
    expect(screen.queryByText(NO_REPORTS_MESSAGE)).not.toBeInTheDocument();
    second.unmount();

    renderPage({
      personal: null,
      local: null,
      errors: ["personal.json을 읽지 못했습니다"],
    });
    expect(screen.queryByText(NO_REPORTS_MESSAGE)).not.toBeInTheDocument();
  });

  it("shows only the register note without rows when this device is not marked", () => {
    renderPage(reportsWith({ plugins: [plugin({ name: "p-ok" })] }, { plugins: [] }), {
      config: configOf({ ...MAC, isThis: false }, HOME),
    });
    expect(screen.queryByRole("tab")).not.toBeInTheDocument();
    expect(screen.getByText("이 장비를 등록하면 장비별 탭으로 보입니다")).toBeInTheDocument();
    expect(screen.getAllByRole("link", { name: "등록 화면으로" })).toHaveLength(1);
    expect(screen.queryByText("p-ok")).not.toBeInTheDocument();
    expect(screen.queryByRole("region")).not.toBeInTheDocument();
    expect(screen.queryByText(/등록한 것만 점검합니다/)).not.toBeInTheDocument();
  });

  it("shows the register note, not the check prompt, without reports when this device is not marked", () => {
    // 처음 켠 때처럼 보고서도 등록한 장비도 없습니다. 이 장비가 없으면 점검한 뒤에도 이 화면에는 탭도 줄도 보이지 않습니다.
    const first = renderPage({ personal: null, local: null, errors: [] }, { config: configOf() });
    expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent("플러그인 관리");
    expect(screen.getByText("이 장비를 등록하면 장비별 탭으로 보입니다")).toBeInTheDocument();
    expect(screen.getByRole("link", { name: "등록 화면으로" })).toHaveAttribute(
      "href",
      "#settings",
    );
    expect(screen.queryByText(NO_REPORTS_MESSAGE)).not.toBeInTheDocument();
    expect(screen.queryByRole("tab")).not.toBeInTheDocument();
    first.unmount();

    // 다른 장비만 등록해 둔 때도 같습니다.
    renderPage({ personal: null, local: null, errors: [] }, { config: configOf(MINI, HOME) });
    expect(screen.getByText("이 장비를 등록하면 장비별 탭으로 보입니다")).toBeInTheDocument();
    expect(screen.queryByText(NO_REPORTS_MESSAGE)).not.toBeInTheDocument();
  });

  it("leaves both pages empty when the config could not be loaded", () => {
    const { container } = renderPage(reportsWith({ plugins: [plugin({ name: "p-ok" })] }), {
      config: null,
    });
    expect(container).toBeEmptyDOMElement();
  });

  it("puts both sections on this device's tab", () => {
    renderPage(reportsWith({ plugins: [plugin({ name: "mine" })] }, { plugins: [] }), {
      config: configOf(MAC, MINI),
    });
    const tabs = screen.getAllByRole("tab");
    expect(tabs.map((t) => t.textContent)).toEqual(["demo-mac", "demo-mini"]);
    expect(screen.getByRole("tab", { name: "demo-mac" })).toHaveAttribute("aria-selected", "true");
    expect(screen.queryByText(REGISTER_FOR_TABS_NOTE)).not.toBeInTheDocument();
    expect(within(screen.getByRole("region", { name: "개인" })).getByText("mine")).toBeVisible();
    expect(screen.getByRole("region", { name: "회사 🔒" })).toBeInTheDocument();
  });

  it("leaves other servers without a tab, and gives a server that is this device one", () => {
    renderPage(reportsWith({ plugins: [plugin()] }), { config: configOf(MAC, HOME) });
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual(["demo-mac"]);
    cleanup();

    renderPage(reportsWith({ plugins: [plugin()] }), {
      config: configOf({ ...HOME, isThis: true }, MINI),
    });
    expect(screen.getAllByRole("tab").map((t) => t.textContent)).toEqual([
      "demo-home",
      "demo-mini",
    ]);
    expect(screen.getByRole("region", { name: "개인" })).toBeVisible();
  });

  it("says other devices' plugins are not read yet", async () => {
    const user = userEvent.setup();
    // 이 장비 표시를 옮긴 뒤처럼 도구가 다른 장비에 남은 설정입니다. 그 항목은 점검하지 않으므로 이 장비 탭에서 세지 않습니다.
    const cfg = config({
      devices: [MAC, MINI],
      thisDevice: "demo-mac",
      items: [itemView({ kind: "tool", name: "demo-old", scope: "personal", device: "demo-mini" })],
    });
    renderPage(reportsWith({ plugins: [plugin({ name: "mine" })] }), { config: cfg });
    expect(screen.queryByText(/아직 점검하지 않았습니다/)).not.toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "demo-mini" }));
    expect(
      screen.getByText(
        "다른 장비의 도구, Claude 플러그인, 마켓플레이스, 스킬은 아직 읽지 않습니다. 다른 장비는 프로그램만 읽습니다.",
      ),
    ).toBeVisible();
    expect(screen.queryByText("mine")).not.toBeInTheDocument();
  });

  it("goes back to this device's tab when the chosen tab is gone", async () => {
    const user = userEvent.setup();
    const reports = reportsWith({ plugins: [plugin({ name: "mine" })] });
    const view = renderPage(reports, { config: configOf(MAC, MINI) });
    await user.click(screen.getByRole("tab", { name: "demo-mini" }));
    view.rerender(<PluginsPage reports={reports} config={configOf(MAC)} error={null} />);
    expect(screen.getByRole("tab", { name: "demo-mac" })).toHaveAttribute("aria-selected", "true");
    expect(within(screen.getByRole("region", { name: "개인" })).getByText("mine")).toBeVisible();
  });

  it("keeps the empty state without reports, with no note and no tabs", () => {
    renderPage({ personal: null, local: null, errors: [] }, { config: configOf(MAC) });
    expect(screen.getByText(NO_REPORTS_MESSAGE)).toBeInTheDocument();
    expect(screen.queryByRole("tab")).not.toBeInTheDocument();
    expect(screen.queryByRole("region", { name: "개인" })).not.toBeInTheDocument();
    cleanup();

    const { container } = renderPage({ personal: null, local: null, errors: [] }, { config: null });
    expect(container).toBeEmptyDOMElement();
  });
});
