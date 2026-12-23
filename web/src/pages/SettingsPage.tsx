import { useCallback, useEffect, useRef, useState } from "react";
import { apiSend } from "../api";
import { EmptyState } from "../components/EmptyState";
import { PageHeader } from "../components/PageHeader";
import { Banner } from "../components/ui/banner";
import { Button } from "../components/ui/button";
import { Dialog } from "../components/ui/dialog";
import { Spinner } from "../components/ui/spinner";
import { registerGuideText } from "../lib/deployActions";
import { thisDeviceOf } from "../lib/devices";
import { itemQuery } from "../lib/items";
import type { ConfigResponse, ItemKind } from "../types";
import { DevicesSection } from "./settings/DevicesSection";
import { FolderPickerContext } from "./settings/FolderField";
import { IdentitySection } from "./settings/IdentitySection";
import { ItemSuggestSection } from "./settings/ItemSuggestSection";
import { ItemsSection } from "./settings/ItemsSection";
import { ProjectsSection } from "./settings/ProjectsSection";
import { SuggestSection } from "./settings/SuggestSection";

// 지우기 확인을 기다리는 것입니다. 장비 항목은 이름이 장비와 종류마다 따로라 장비(device)와 종류(itemKind)도 함께 둡니다.
type PendingKind = "item" | "project" | "device";
type Pending =
  | { kind: "project"; name: string; onSending: () => void }
  | { kind: "device"; name: string; onSending: () => void }
  | {
      kind: "item";
      device: string | null;
      itemKind: ItemKind;
      name: string;
      onSending: () => void;
    };

// 지우는 요청의 주소입니다. 프로젝트와 장비는 경로에, 장비 항목은 쿼리(?device=…&kind=…&name=…, 장비가 정해지지 않은 항목은 ?kind=…&name=…)에 이름을 넣습니다.
// encodeURIComponent: 이름의 공백·슬래시·@ 같은 글자를 주소에 안전하게 넣습니다.
function deletePath(pending: Pending): string {
  if (pending.kind === "item") {
    return `/api/items${itemQuery(pending.itemKind, pending.name, pending.device)}`;
  }
  const base = pending.kind === "project" ? "/api/projects" : "/api/devices";
  return `${base}/${encodeURIComponent(pending.name)}`;
}

// 지우기 확인 대화상자의 제목과 글입니다.
const DELETE_TITLE: Record<PendingKind, string> = {
  item: "항목 삭제",
  project: "프로젝트 삭제",
  device: "장비 삭제",
};
const DELETE_TEXT: Record<PendingKind, (name: string) => string> = {
  item: (name) => `${name} 항목을 등록에서 뺍니다. 폴더와 설치된 것은 지우지 않습니다.`,
  project: (name) => `${name} 프로젝트를 등록에서 뺍니다. 폴더와 파일은 지우지 않습니다.`,
  device: (name) => `${name} 장비를 등록에서 뺍니다.`,
};

export const SETTINGS_INFO = {
  title: "등록",
  description: "관리할 장비와 프로젝트, 장비 항목을 등록합니다.",
};

const STORAGE_NOTE =
  "이 설정은 이 맥의 ~/.config/system-ops/ 에만 저장되고 저장소에는 들어가지 않습니다.";
const NO_CONFIG_MESSAGE = "설정을 불러오지 못했습니다. 위쪽 오류 문구를 확인하세요";

// 등록 화면: 장비, 등록한 프로젝트, 추천, 개인 계정, 등록한 항목, 항목 추천. 보고서 없이 열립니다. (프로젝트를 먼저 등록해야 점검할 수 있기 때문입니다)
// 설정은 위에서 받아 다시 불러오고, 추천과 항목 추천은 SuggestSection과 ItemSuggestSection이 따로 불러옵니다.
export function SettingsPage({
  config,
  refresh,
  reportError,
  guide,
  onDismissGuide,
}: {
  // 설정을 불러오지 못했으면 null입니다. 이유는 위쪽 오류 띠가 보여 줍니다.
  config: ConfigResponse | null;
  // 설정(과 보고서)을 다시 불러옵니다.
  refresh: () => Promise<void>;
  // 위쪽 오류 띠로 오류를 보냅니다.
  reportError: (e: unknown) => void;
  // 등록하지 않은 것의 링크로 옮겼을 때 위쪽 안내 띠에 쓰는 서버 이름입니다. 없거나 null이면 띠가 없습니다.
  guide?: string | null;
  // 안내 띠의 닫기를 누르면 부릅니다.
  onDismissGuide?: () => void;
}) {
  // 지우기 확인을 기다리는 것(장비 항목, 프로젝트, 장비)과, 지우는 중인지
  const [pending, setPending] = useState<Pending | null>(null);
  const [deleting, setDeleting] = useState(false);
  // 지운 뒤 초점을 옮길 구역 제목입니다. (useRef: 그려진 요소를 가리키는 상자)
  const itemsHeading = useRef<HTMLHeadingElement>(null);
  const projectsHeading = useRef<HTMLHeadingElement>(null);
  const devicesHeading = useRef<HTMLHeadingElement>(null);
  // 초점을 옮겨 달라는 요청입니다. 매번 새 객체라서 또 지워도 효과가 다시 돕니다.
  const [focusRequest, setFocusRequest] = useState<{ kind: PendingKind } | null>(null);
  // 바뀌면 추천(suggestKey)과 항목 추천(itemSuggestKey)을 다시 불러옵니다.
  // 추천은 프로젝트나 개인 계정이 바뀌면 후보의 표시(같은 저장소, 추정 구분)가 달라지고, 도구로 등록한 폴더는 후보에서 빠집니다.
  // 항목 추천은 프로젝트로 등록한 폴더와 등록한 항목이 후보에서 빠지고, 이 장비를 등록했는지에 따라 프로그램 후보의 안내가 달라집니다.
  // 각 추천 구역은 자기 안에서 바꾼 뒤 스스로 다시 불러오므로, 다른 추천만 다시 불러오게 합니다.
  const [suggestKey, setSuggestKey] = useState(0);
  const [itemSuggestKey, setItemSuggestKey] = useState(0);
  // 개인 계정, 항목 추천에서 바꾼 뒤
  const refreshWithSuggestions = useCallback(async () => {
    await refresh();
    setSuggestKey((key) => key + 1);
  }, [refresh]);
  // 장비, 추천에서 바꾼 뒤
  const refreshWithItemSuggestions = useCallback(async () => {
    await refresh();
    setItemSuggestKey((key) => key + 1);
  }, [refresh]);
  // 프로젝트나 장비 항목을 등록·수정·삭제한 뒤
  const refreshWithAllSuggestions = useCallback(async () => {
    await refresh();
    setSuggestKey((key) => key + 1);
    setItemSuggestKey((key) => key + 1);
  }, [refresh]);

  // 요청이 생기면, 화면을 다시 그린 뒤에 제목으로 초점을 옮깁니다.
  // 바로 focus()를 부르지 않는 이유: 대화상자가 닫히면서 원래 단추로 초점을 되돌리는데, 그것이 나중에 일어나면 덮어씁니다.
  // 같은 그림 갱신 안에서는 자식(대화상자)의 정리가 부모의 효과보다 먼저 돌므로, 여기서 하면 순서가 맞습니다.
  useEffect(() => {
    if (!focusRequest) return;
    const headings = { item: itemsHeading, project: projectsHeading, device: devicesHeading };
    headings[focusRequest.kind].current?.focus();
  }, [focusRequest]);

  async function confirmDelete() {
    if (pending === null) return;
    const { kind } = pending;
    // 프로젝트나 장비 항목을 지우면 두 추천이 모두 달라지므로(후보로 다시 나옵니다) 추천까지 다시 불러옵니다.
    const reload = kind === "device" ? refresh : refreshWithAllSuggestions;
    setDeleting(true);
    try {
      // 돌아간 의견의 안내 줄과 구분을 바꿔 지운 칸의 줄은 그 구역의 다음 저장이 시작될 때 지우므로, 지우는 요청도 보내기 직전에 지웁니다.
      pending.onSending();
      await apiSend("DELETE", deletePath(pending));
      setPending(null);
      // refresh는 설정과 보고서를 함께 불러옵니다.
      await reload();
      // 지운 줄의 단추가 사라지므로 초점이 body로 떨어지지 않게, 그 구역의 제목으로 옮깁니다.
      setFocusRequest({ kind });
    } catch (e) {
      setPending(null);
      // 이미 지워졌을 수 있으니 목록을 먼저 새로 불러오고, 그다음에 오류를 알립니다.
      // (불러오기가 오류 띠를 지우므로 순서를 바꾸면 안 됩니다)
      await reload();
      reportError(e);
    } finally {
      setDeleting(false);
    }
  }

  return (
    <section className="space-y-5">
      <PageHeader title={SETTINGS_INFO.title} description={SETTINGS_INFO.description} />
      {guide && (
        <Banner tone="info" onDismiss={onDismissGuide}>
          {registerGuideText(guide)}
        </Banner>
      )}
      <p className="text-[13px] text-muted-foreground">{STORAGE_NOTE}</p>
      {config?.notices.map((notice) => (
        <p key={notice} className="text-[13px] text-muted-foreground">
          {notice}
        </p>
      ))}
      {config === null ? (
        <EmptyState>{NO_CONFIG_MESSAGE}</EmptyState>
      ) : (
        <FolderPickerContext value={config.folderPicker}>
          <DevicesSection
            devices={config.devices}
            hasThisDevice={thisDeviceOf(config) !== null}
            refresh={refreshWithItemSuggestions}
            reportError={reportError}
            onDelete={(name, onSending) => setPending({ kind: "device", name, onSending })}
            headingRef={devicesHeading}
          />
          <ProjectsSection
            projects={config.projects}
            devices={config.devices}
            refresh={refreshWithAllSuggestions}
            reportError={reportError}
            onDelete={(name, onSending) => setPending({ kind: "project", name, onSending })}
            headingRef={projectsHeading}
          />
          <SuggestSection
            roots={config.roots}
            refresh={refreshWithItemSuggestions}
            reportError={reportError}
            reloadKey={suggestKey}
          />
          <IdentitySection
            logins={config.identity.personalGithubLogins}
            refresh={refreshWithSuggestions}
            reportError={reportError}
          />
          <ItemsSection
            items={config.items}
            devices={config.devices}
            knownSources={config.knownSources}
            refresh={refreshWithAllSuggestions}
            reportError={reportError}
            onDelete={(item, onSending) =>
              setPending({
                kind: "item",
                onSending,
                device: item.device,
                itemKind: item.kind,
                name: item.name,
              })
            }
            headingRef={itemsHeading}
          />
          <ItemSuggestSection
            roots={config.itemRoots}
            refresh={refreshWithSuggestions}
            reportError={reportError}
            reloadKey={itemSuggestKey}
          />
        </FolderPickerContext>
      )}
      <Dialog
        open={pending !== null}
        onClose={() => {
          if (!deleting) setPending(null);
        }}
        title={pending === null ? null : DELETE_TITLE[pending.kind]}
        description={pending !== null && DELETE_TEXT[pending.kind](pending.name)}
        footer={
          <>
            <Button onClick={() => setPending(null)} disabled={deleting}>
              취소
            </Button>
            <Button variant="danger" onClick={() => void confirmDelete()} disabled={deleting}>
              {deleting && <Spinner />}
              삭제
            </Button>
          </>
        }
      />
    </section>
  );
}
