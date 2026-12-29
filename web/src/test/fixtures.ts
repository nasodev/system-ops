// 시험에서 쓰는 가짜 값 만들기입니다. 이름은 코드의 표에 든 공개 이름 여덟(KNOWN_SOURCES) 말고는 모두 example·demo 같은 가짜입니다.
import type { ProgramRow } from "../lib/programs";
import type {
  BotRecord,
  CandidateView,
  ConfigResponse,
  DeployedContainer,
  DeployedProject,
  DeploySection,
  DeviceSection,
  DeviceView,
  Finding,
  ItemCandidate,
  ItemView,
  KnownSourceView,
  LookupStatus,
  PluginStatus,
  ProgramVersion,
  ProjectSummary,
  ProjectView,
  Report,
  ReportFile,
  UnregisteredDeploy,
  UpdateLog,
  UpdateRecord,
} from "../types";

export function finding(overrides: Partial<Finding> = {}): Finding {
  return {
    id: "vuln.package:api/npm/demo@1.0.0",
    scope: "personal",
    menu: "project",
    severity: "medium",
    category: "security",
    project: "api",
    host: null,
    title: "알려진 취약점이 있습니다",
    detail: "",
    evidence: [],
    suggestion: null,
    firstSeen: "2026-11-01T00:00:00Z",
    lastSeen: "2026-11-01T00:00:00Z",
    ...overrides,
  };
}

export function lookup(overrides: Partial<LookupStatus> = {}): LookupStatus {
  return {
    source: "osv",
    ok: true,
    error: null,
    at: "2026-11-01T00:00:00Z",
    cached: false,
    ...overrides,
  };
}

export function report(file: ReportFile, overrides: Partial<Report> = {}): Report {
  return {
    schemaVersion: 7,
    file,
    generatedAt: "2026-11-01T00:00:00Z",
    projects: [],
    devices: [],
    findings: [],
    plugins: [],
    lookups: [],
    ...overrides,
  };
}

// 프로젝트 한 줄(ProjectSummary)입니다. 기본값은 git 저장소이고, 원격이 하나 있으며 점검한 상태입니다.
export function project(overrides: Partial<ProjectSummary> = {}): ProjectSummary {
  return {
    scope: "personal",
    name: "api",
    kind: "service",
    isGit: true,
    stack: { runtimes: [], frameworks: [], lockfiles: [] },
    git: {
      branch: "main",
      head: null,
      remotes: [
        {
          name: "origin",
          url: "https://example.com/demo/api.git",
          hasCredentials: false,
          transport: "https",
          host: "example.com",
        },
      ],
      lastCommitAt: "2026-11-01T00:00:00Z",
      from: "folder",
      fetchedAt: null,
    },
    packages: { total: 0, private: 0 },
    // 런타임·프레임워크·패키지가 없는 프로젝트에 Rust가 내리는 판정입니다.
    verdict: { upgrade: "none", security: "none", unverifiedSources: [] },
    checkedAt: "2026-11-01T00:00:00Z",
    skipped: null,
    ...overrides,
  };
}

// 프로그램 한 줄(ProgramVersion)입니다. 기본값은 최신 버전을 읽은 줄이고, 읽은 파일 같은 칸은 비어 있습니다.
export function program(overrides: Partial<ProgramVersion> = {}): ProgramVersion {
  return {
    name: "demo-tool",
    status: "latest",
    problem: null,
    version: "1.0.0",
    latest: "1.0.0",
    readAt: null,
    file: null,
    real: null,
    install: null,
    others: [],
    ...overrides,
  };
}

// 프로그램 표의 줄 하나(ProgramRow)입니다. 기본값은 demo-mini에서 뒤처진 claude이고 단추의 조건 1~3이 참입니다.
export function programRow(overrides: Partial<ProgramRow> = {}): ProgramRow {
  return {
    name: "claude",
    version: "2.1.97",
    latest: "2.1.98",
    status: "behind",
    statusLabel: "뒤처짐",
    suggestion: null,
    installText: "Claude 설치 프로그램",
    note: null,
    details: [],
    remark: null,
    vuln: null,
    vulnMissed: false,
    opinionLine: "자동 업데이트 (올려도 됨)",
    orderLine: null,
    lastUpdate: null,
    lastUpdateDimmed: false,
    guidePlace: null,
    update: { device: "demo-mini" },
    ...overrides,
  };
}

// 장비 구역 하나(DeviceSection)입니다. 기본값은 이 장비(demo-mac)를 읽었고 프로그램 줄이 없는 구역입니다.
export function deviceSection(overrides: Partial<DeviceSection> = {}): DeviceSection {
  return {
    name: "demo-mac",
    state: "read",
    reason: null,
    triedAt: "2026-11-01T00:00:00Z",
    checkedAt: "2026-11-01T00:00:00Z",
    shellPath: null,
    programs: [],
    ...overrides,
  };
}

// 기록 한 줄(UpdateRecord)입니다. 기본값은 올려도 됨의 길로 2.1.97 → 2.1.98을 올린 claude입니다.
export function updateRecord(overrides: Partial<UpdateRecord> = {}): UpdateRecord {
  return {
    at: "2026-12-16T12:40:00Z",
    route: "allowed",
    kind: "program",
    name: "claude",
    from: "2.1.97",
    to: "2.1.98",
    after: "2.1.98",
    result: "done",
    ...overrides,
  };
}

// 봇이 자기 명령으로 한 일 한 줄(BotRecord)입니다. 기본값은 1.2.3 → 1.3.0을 깔았고 점검이 확인한 demo-cli입니다.
export function botRecord(overrides: Partial<BotRecord> = {}): BotRecord {
  return {
    at: "2026-12-17T07:10:00Z",
    name: "demo-cli",
    from: "1.2.3",
    to: "1.3.0",
    result: "ok",
    mark: "confirmed",
    ...overrides,
  };
}

// 장비 구역의 기록 칸(UpdateLog)입니다. 기본값은 이번 점검에서 읽었고 기록이 없는 칸입니다.
export function updateLog(overrides: Partial<UpdateLog> = {}): UpdateLog {
  return {
    state: "read",
    triedAt: "2026-12-17T00:02:00Z",
    readAt: "2026-12-17T00:02:00Z",
    dropped: 0,
    records: [],
    ...overrides,
  };
}

// 본보기 커밋의 마흔 자입니다. 손으로 적지 않고 본보기의 앞 일곱 자에 0을 붙여 늘입니다.
const DEMO_COMMIT = `4f2a9c1${"0".repeat(33)}`;

// 떠 있는 것의 컨테이너 한 줄(DeployedContainer)입니다. 기본값은 본보기의 demo-blog-web-1(도는 중, 상태 확인 통과, 다시 시작 0)입니다.
export function deployedContainer(overrides: Partial<DeployedContainer> = {}): DeployedContainer {
  return {
    name: "demo-blog-web-1",
    service: "web",
    image: "ghcr.io/demo/demo-blog:latest",
    status: "running",
    health: "healthy",
    restarts: 0,
    exitCode: 0,
    commit: DEMO_COMMIT,
    ...overrides,
  };
}

// 떠 있는 프로젝트의 이어진 줄(DeployedProject)입니다. 기본값은 본보기의 demo-blog(이미지 라벨, 기준 가지보다 3커밋 뒤)입니다.
export function deployedProject(overrides: Partial<DeployedProject> = {}): DeployedProject {
  return {
    name: "demo-blog",
    linkedBy: "source-label",
    lastSeenAt: "2026-12-12T01:00:13Z",
    commit: { value: DEMO_COMMIT, source: "image-label", partial: false },
    compare: {
      result: "behind",
      reason: null,
      base: "main",
      baseCommit: "a1b2c3d",
      behind: 3,
      ahead: 0,
    },
    folders: [{ path: "~/dev/demo-blog", branch: "main" }],
    containers: [deployedContainer()],
    ...overrides,
  };
}

// 떠 있는 프로젝트의 못 찾은 줄입니다. 기본값은 본보기의 demo-wiki(본 적이 없음)입니다.
export function missingProject(overrides: Partial<DeployedProject> = {}): DeployedProject {
  return {
    name: "demo-wiki",
    linkedBy: null,
    lastSeenAt: null,
    commit: { value: null, source: "unknown", partial: false },
    compare: {
      result: "unknown",
      reason: "no-commit",
      base: null,
      baseCommit: null,
      behind: null,
      ahead: null,
    },
    folders: [],
    containers: [],
    ...overrides,
  };
}

// [Q1] 등록하지 않은 것 한 줄(UnregisteredDeploy)입니다. 기본값은 본보기의 demo-shop(github.com의 개인 저장소, 다 읽음)입니다.
export function unregisteredDeploy(
  overrides: Partial<UnregisteredDeploy> = {},
): UnregisteredDeploy {
  return {
    name: "demo-shop",
    compose: true,
    repo: "demo/demo-shop",
    repoFromParent: false,
    repoHost: "github.com",
    sameRepoAs: [],
    unread: null,
    containers: [
      deployedContainer({
        name: "demo-shop-app-1",
        service: "app",
        image: "ghcr.io/demo/demo-shop:latest",
        health: "none",
        commit: null,
      }),
    ],
    ...overrides,
  };
}

// 떠 있는 것의 칸(DeploySection)입니다. 기본값은 설계 본보기 그대로입니다(가르지 못한 묶음 demo-cache가 있어 unsorted가 1).
export function deploySection(overrides: Partial<DeploySection> = {}): DeploySection {
  return {
    state: "read",
    triedAt: "2026-12-12T01:00:13Z",
    readAt: "2026-12-12T01:00:13Z",
    unsorted: 1,
    withheld: 0,
    projects: [deployedProject(), missingProject()],
    // [Q1] 본보기의 등록하지 않은 것 둘(가르지 못한 묶음 demo-cache와 demo-shop)입니다.
    unregistered: [
      unregisteredDeploy({
        name: "demo-cache",
        repo: null,
        repoHost: null,
        unread: "timeout",
        containers: [
          deployedContainer({
            name: "demo-cache-redis-1",
            service: "redis",
            image: "redis:7",
            health: "none",
            commit: null,
          }),
        ],
      }),
      unregisteredDeploy(),
    ],
    ...overrides,
  };
}

// 개인 서버 demo-home의 장비 구역입니다. 기본값은 설계 7.7의 본보기 구역(deploy 칸까지)입니다.
export function serverSection(overrides: Partial<DeviceSection> = {}): DeviceSection {
  return deviceSection({
    name: "demo-home",
    triedAt: "2026-12-12T01:00:13Z",
    checkedAt: "2026-12-12T01:00:13Z",
    shellPath: "ok",
    deploy: deploySection(),
    ...overrides,
  });
}

// 플러그인 한 줄(PluginStatus)입니다. 기본값은 이 장비(demo-mac)에서 찾았고, 모두 최신이며, 변경이 없는 도구입니다.
export function plugin(overrides: Partial<PluginStatus> = {}): PluginStatus {
  return {
    name: "demo-plugin",
    kind: "tool",
    scope: "personal",
    version: "1.2.0",
    head: "abcdef1234567890",
    latest: "1.2.0",
    upstream: "up-to-date",
    dirty: 0,
    found: true,
    marketplace: null,
    device: "demo-mac",
    ...overrides,
  };
}

// 등록한 프로젝트 한 줄(ProjectView)입니다. 기본값은 원격과 폴더가 있는 개인 프로젝트입니다.
export function projectView(overrides: Partial<ProjectView> = {}): ProjectView {
  return {
    name: "demo-blog",
    scope: "personal",
    remote: "git@example.com:demo/demo-blog.git",
    path: "~/code/demo-blog",
    noRemote: false,
    ...overrides,
  };
}

// 등록한 장비 한 줄(DeviceView)입니다. 기본값은 이 장비가 아니고 ssh 별칭과 항목, 같은 별칭의 회사 서버가 없는 회사 개발 PC입니다.
export function deviceView(overrides: Partial<DeviceView> = {}): DeviceView {
  return {
    name: "demo-mac",
    kind: "pc",
    scope: "company",
    isThis: false,
    projects: [],
    ssh: null,
    items: 0,
    companyOnAlias: [],
    ...overrides,
  };
}

// 추천 후보 한 줄(CandidateView)입니다. 기본값은 원격이 하나이고 바로 등록할 수 있는 개인 후보입니다.
export function candidate(overrides: Partial<CandidateView> = {}): CandidateView {
  return {
    name: "demo-notes",
    path: "~/code/demo-notes",
    remote: "git@example.com:demo/demo-notes.git",
    remoteChoices: [],
    subdir: null,
    stack: ["Next.js"],
    guessedScope: "personal",
    sameRepoAs: null,
    cannotRegister: null,
    hidden: false,
    ...overrides,
  };
}

// 등록한 장비 항목 한 줄(ItemView)입니다. 기본값은 명령도 읽는 곳도 적지 않고 장비가 정해지지 않은 프로그램입니다.
// 프로그램 항목은 updateText를 넘기지 않았으면 update로 채웁니다(undefined를 적어 넘기면 채우지 않습니다).
// 장비의 까닭과 런타임 기본의 글은 서버의 것이라 시험이 직접 넘깁니다.
export function itemView(overrides: Partial<ItemView> = {}): ItemView {
  const item: ItemView = {
    kind: "program",
    name: "demo-cli",
    scopeLocked: false,
    skills: 0,
    device: null,
    ...overrides,
  };
  if (item.kind === "program" && !("updateText" in overrides)) {
    item.updateText =
      item.update === "allow"
        ? "자동 업데이트 (올려도 됨)"
        : item.update === "never"
          ? "안내만 (잠금)"
          : "자동 업데이트";
  }
  return item;
}

// 항목 추천 후보 한 줄(ItemCandidate)입니다. 기본값은 원격이 있어 올릴 수 있는 회사 도구입니다.
export function itemCandidate(overrides: Partial<ItemCandidate> = {}): ItemCandidate {
  return {
    kind: "tool",
    name: "demo-kit",
    group: "upgradable",
    key: "~/tools/demo-kit",
    scope: "company",
    scopeLocked: false,
    path: "~/tools/demo-kit",
    remoteName: "origin",
    remote: "https://example.com/demo/demo-kit.git",
    skills: 0,
    note: null,
    cannotRegister: null,
    hidden: false,
    ...overrides,
  };
}

// 코드가 이름으로 아는 프로그램의 읽는 곳 여덟 줄입니다. 화면 서버가 설정 응답의 knownSources에 싣는 것과 같은 값이고 차례도 같습니다.
export const KNOWN_SOURCES: KnownSourceView[] = [
  {
    name: "claude",
    source: "npm:@anthropic-ai/claude-code",
    byInstall: [{ kind: "claude-native", source: "github:anthropics/claude-code" }],
  },
  { name: "codex", source: "npm:@openai/codex", byInstall: [] },
  { name: "pm2", source: "npm:pm2", byInstall: [] },
  { name: "node", source: "endoflife:nodejs", byInstall: [] },
  { name: "python3", source: "endoflife:python", byInstall: [] },
  { name: "docker", source: "endoflife:docker-engine", byInstall: [] },
  { name: "gh", source: "github:cli/cli", byInstall: [] },
  { name: "rustc", source: "github:rust-lang/rust", byInstall: [] },
];

// 설정 응답(ConfigResponse)입니다. 기본값은 등록한 것이 없는 설정입니다.
export function config(overrides: Partial<ConfigResponse> = {}): ConfigResponse {
  return {
    projects: [],
    roots: [],
    notices: [],
    items: [],
    itemRoots: [],
    identity: { personalGithubLogins: [] },
    companyMarketplaces: [],
    claudeEnabled: true,
    devices: [],
    thisDevice: null,
    folderPicker: false,
    knownSources: KNOWN_SOURCES,
    ...overrides,
  };
}
