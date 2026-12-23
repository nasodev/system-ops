import { useId, useState } from "react";
import { apiSend } from "../../api";
import { EmptyState } from "../../components/EmptyState";
import { Button } from "../../components/ui/button";
import { Spinner } from "../../components/ui/spinner";
import { Table, TableBody, TableHead, TableHeader, TableRow } from "../../components/ui/table";
import { candidateRequest } from "../../lib/settings";
import type { CandidateView, Scope, SuggestionsResponse } from "../../types";
import { CandidateRow, HiddenRow, isPickable } from "./CandidateRow";
import { AlertText, LoadingText } from "./FormParts";
import { SuggestRoots, type RootTexts } from "./SuggestRoots";
import { useSuggestions } from "./useSuggestions";

// 사용자가 줄마다 바꾼 값입니다. 건드리지 않은 칸은 없으므로, 구분은 서버가 추정한 값을 씁니다.
type Pick = { checked?: boolean; scope?: Scope; remoteName?: string };

const query = (path: string) => `?path=${encodeURIComponent(path)}`;
// 후보 하나를 가리키는 글입니다. (폴더)
const keyOf = (c: CandidateView) => c.path;
// 목록에서 고를 수 있는 후보: 숨기지 않았고 등록할 수 없는 까닭이 없습니다.
// 원격을 골라야 하는 후보는 아직 안 골랐어도 넣습니다. (먼저 바꿔 둔 구분이 다시 불러올 때 사라지지 않게)
// 목록을 새로 받으면 그 밖의 후보에 남은 고른 값과 거절된 까닭은 버립니다.
const selectableOf = (r: SuggestionsResponse) =>
  r.candidates.filter((c) => !c.hidden && c.cannotRegister === null);

// 훑는 폴더 목록과 양식의 이름표입니다.
const ROOT_TEXTS: RootTexts = { list: "훑는 폴더", field: "훑을 폴더", placeholder: "~/code" };

// 추천: 훑는 폴더 아래의 폴더 가운데 아직 등록하지 않은 것을 골라 한꺼번에 등록합니다.
// 추천 목록은 이 구역이 직접 불러옵니다. 처음 그려질 때, reloadKey가 바뀔 때(프로젝트·개인 계정·장비 항목이 바뀐 뒤), 이 구역에서 바꾼 뒤에 다시 불러옵니다.
export function SuggestSection({
  roots,
  refresh,
  reportError,
  reloadKey,
}: {
  // 훑는 폴더 목록(설정에서 옵니다)
  roots: string[];
  // 설정을 다시 불러옵니다. (추천은 이 구역이 스스로 다시 불러옵니다)
  refresh: () => Promise<void>;
  reportError: (e: unknown) => void;
  // 바뀌면 추천을 다시 불러옵니다.
  reloadKey: number;
}) {
  const headingId = useId();
  const [showHidden, setShowHidden] = useState(false);
  const {
    data,
    loadError,
    busy,
    actionError,
    headingRef,
    pickOf,
    failureOf,
    setPick,
    changed,
    run,
    registerSelected,
  } = useSuggestions<SuggestionsResponse, CandidateView, Pick>({
    path: "/api/suggestions",
    keyOf,
    selectableOf,
    refresh,
    reportError,
    reloadKey,
  });

  const candidates = data?.candidates ?? [];
  const visible = candidates.filter((c) => !c.hidden);
  const hidden = candidates.filter((c) => c.hidden);
  // 숨긴 것이 하나도 없으면 단추가 사라지므로, 보기도 함께 끕니다.
  if (showHidden && data !== null && hidden.length === 0) setShowHidden(false);
  const scopeOf = (c: CandidateView): Scope => pickOf(c).scope ?? c.guessedScope;
  const remoteOf = (c: CandidateView) => pickOf(c).remoteName ?? "";
  const isChecked = (c: CandidateView) => !!pickOf(c).checked && isPickable(c, remoteOf(c));
  const selected = visible.filter(isChecked);

  // 고른 후보를 줄 순서대로 하나씩 등록합니다. 거절된 줄은 까닭과 함께 고른 채로 남습니다.
  const registerChecked = () =>
    registerSelected(selected, (c) =>
      apiSend("POST", "/api/projects", candidateRequest(c, scopeOf(c), remoteOf(c))),
    );

  return (
    <section aria-labelledby={headingId} className="space-y-3">
      <div className="flex items-center gap-2">
        {/* 숨기기·다시 보이기·폴더 빼기 뒤에 초점이 사라졌으면 초점을 받는 제목입니다. */}
        <h2
          id={headingId}
          ref={headingRef}
          tabIndex={-1}
          className="text-sm font-semibold outline-none"
        >
          추천
        </h2>
        {data && <span className="text-xs text-muted-foreground">({visible.length})</span>}
      </div>
      <SuggestRoots
        roots={roots}
        texts={ROOT_TEXTS}
        endpoint="/api/suggest/roots"
        busy={busy}
        onChanged={changed}
        onRemove={(path) => void run(() => apiSend("DELETE", `/api/suggest/roots${query(path)}`))}
        reportError={reportError}
      />
      {data?.missingRoots.map((root) => (
        <p key={root} className="text-[13px] text-sev-urgent">
          폴더를 찾을 수 없습니다: {root}
        </p>
      ))}
      {loadError && <AlertText>{loadError}</AlertText>}
      {data === null && loadError === null && <LoadingText />}
      {data &&
        (visible.length === 0 ? (
          <EmptyState>추천할 것이 없습니다. 훑을 폴더를 더해 보세요</EmptyState>
        ) : (
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>
                  <span className="sr-only">고르기</span>
                </TableHead>
                <TableHead>이름</TableHead>
                <TableHead>구분</TableHead>
                <TableHead>원격</TableHead>
                <TableHead>스택</TableHead>
                <TableHead>
                  <span className="sr-only">숨기기</span>
                </TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {visible.map((c) => (
                <CandidateRow
                  key={c.path}
                  candidate={c}
                  checked={isChecked(c)}
                  scope={scopeOf(c)}
                  remoteName={remoteOf(c)}
                  failure={failureOf(c)}
                  disabled={busy}
                  onCheck={(checked) => setPick(c, { checked })}
                  onScope={(scope) => setPick(c, { scope })}
                  onRemote={(remoteName) =>
                    // 원격을 다시 비우면 고른 표시도 풉니다.
                    setPick(c, remoteName === "" ? { remoteName, checked: false } : { remoteName })
                  }
                  onHide={() =>
                    void run(() => apiSend("POST", "/api/suggest/hidden", { path: c.path }))
                  }
                />
              ))}
            </TableBody>
          </Table>
        ))}
      <div className="flex flex-wrap items-center gap-2">
        <Button
          variant="primary"
          disabled={busy || selected.length === 0}
          onClick={() => void registerChecked()}
        >
          {busy && <Spinner />}
          고른 것 등록
        </Button>
        {hidden.length > 0 && (
          <Button
            className="ml-auto"
            aria-expanded={showHidden}
            onClick={() => setShowHidden((open) => !open)}
          >
            {showHidden ? "숨긴 것 감추기" : `숨긴 것 보기 (${hidden.length})`}
          </Button>
        )}
      </div>
      {actionError && <AlertText>{actionError}</AlertText>}
      {showHidden && hidden.length > 0 && (
        <ul aria-label="숨긴 추천" className="space-y-1.5 rounded-lg border border-border p-3">
          {hidden.map((c) => (
            <HiddenRow
              key={c.path}
              candidate={c}
              disabled={busy}
              onShow={() =>
                void run(() => apiSend("DELETE", `/api/suggest/hidden${query(c.path)}`))
              }
            />
          ))}
        </ul>
      )}
    </section>
  );
}
