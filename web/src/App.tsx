import { Banner } from "./components/ui/banner";
import { Spinner } from "./components/ui/spinner";
import { AppShell } from "./layout/AppShell";
import type { PageId } from "./layout/menu";
import { NoTokenScreen } from "./layout/NoTokenScreen";
import { SideNav } from "./layout/SideNav";
import { StatusArea } from "./layout/StatusArea";
import { TopBar } from "./layout/TopBar";
import { allFindings, hasLoadError } from "./lib/reports";
import { CHECK_WAITS_TITLE } from "./lib/update";
import { PluginsPage } from "./pages/PluginsPage";
import { ProgramsPage } from "./pages/ProgramsPage";
import { ProjectsPage } from "./pages/ProjectsPage";
import { SettingsPage } from "./pages/SettingsPage";
import { useAutoCheck } from "./state/useAutoCheck";
import { useHashRoute } from "./state/useHashRoute";
import { useNow } from "./state/useNow";
import { RegisterGuideContext, useRegisterGuide } from "./state/useRegisterGuide";
import { useReports, type ReportsApi } from "./state/useReports";

const AUTO_CHECK_NOTE = "오래된 결과라 다시 점검하는 중…";

export function App() {
  const page = useHashRoute();
  const data = useReports();
  const now = useNow();
  const autoChecking = useAutoCheck(data);
  // 등록하지 않은 것의 링크로 옮긴 등록 화면 위쪽의 안내 띠입니다. 훅이라 이른 return보다 앞에서 부릅니다.
  const guide = useRegisterGuide(page);

  if (data.needsToken) return <NoTokenScreen />;

  return (
    <AppShell
      nav={<SideNav current={page} findings={allFindings(data.reports)} />}
      header={
        <TopBar
          reports={data.reports}
          now={now}
          checking={data.checking}
          onCheck={() => void data.runCheck()}
          blocked={data.updates.busy ? CHECK_WAITS_TITLE : undefined}
        />
      }
    >
      <RegisterGuideContext value={guide.show}>
        {autoChecking && (
          <Banner tone="info" icon={<Spinner className="text-accent" />} className="mb-4">
            {AUTO_CHECK_NOTE}
          </Banner>
        )}
        <StatusArea
          error={data.error}
          notice={data.notice}
          reportErrors={data.reports?.errors ?? []}
          warnings={data.warnings}
          onDismissError={data.dismissError}
        />
        <PageContent
          page={page}
          data={data}
          now={now}
          guide={guide.server}
          onDismissGuide={guide.dismiss}
        />
      </RegisterGuideContext>
    </AppShell>
  );
}

function PageContent({
  page,
  data,
  now,
  guide,
  onDismissGuide,
}: {
  page: PageId;
  data: ReportsApi;
  now: Date;
  // 등록 화면 위쪽의 안내 띠에 쓰는 서버 이름입니다. 띠가 없으면 null입니다.
  guide: string | null;
  // 안내 띠의 닫기입니다.
  onDismissGuide: () => void;
}) {
  if (!data.loaded) {
    return (
      <p className="flex items-center gap-2 text-muted-foreground">
        <Spinner /> 불러오는 중…
      </p>
    );
  }

  // 불러오기에 실패했으면 오류 띠만 보이고, "점검 결과가 없습니다" 같은 빈 상태는 보이지 않습니다.
  // 설정 화면은 보고서가 없어도 열립니다. 프로젝트를 먼저 등록해야 점검할 수 있기 때문입니다.
  if (page !== "settings" && hasLoadError(data)) return null;

  // 보고서가 없을 때의 안내(빈 상태)는 화면마다 스스로 정합니다.
  switch (page) {
    case "programs":
      return (
        <ProgramsPage
          reports={data.reports}
          config={data.config}
          error={data.error}
          now={now}
          // [Q1] 개인 서버 탭의 단추 둘이 씁니다.
          refresh={data.refresh}
          reportError={data.reportError}
          checking={data.checking}
          updates={data.updates}
        />
      );
    case "plugins":
      return <PluginsPage reports={data.reports} config={data.config} error={data.error} />;
    case "projects":
      return (
        <ProjectsPage
          reports={data.reports}
          error={data.error}
          now={now}
          registered={data.config?.projects ?? null}
        />
      );
    case "settings":
      return (
        <SettingsPage
          config={data.config}
          refresh={data.refresh}
          reportError={data.reportError}
          guide={guide}
          onDismissGuide={onDismissGuide}
        />
      );
  }
}
