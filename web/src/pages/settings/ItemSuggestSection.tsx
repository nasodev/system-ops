import { useId, useState, type ReactNode } from "react";
import { apiSend, type HideItemRequest } from "../../api";
import { EmptyState } from "../../components/EmptyState";
import { Badge } from "../../components/ui/badge";
import { Button } from "../../components/ui/button";
import { Spinner } from "../../components/ui/spinner";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "../../components/ui/table";
import {
  DEFAULT_REMOTE,
  GROUP_LABEL,
  ITEM_KIND_LABEL,
  candidateRequest,
  groupCandidates,
} from "../../lib/items";
import type { CandidateGroup, ItemCandidate, ItemSuggestionsResponse, Scope } from "../../types";
import { AlertText, LoadingText, ScopeSelect } from "./FormParts";
import { SuggestRoots, type RootTexts } from "./SuggestRoots";
import { useSuggestions } from "./useSuggestions";

// 사용자가 줄마다 바꾼 값입니다. 건드리지 않은 칸은 없으므로, 구분은 조사가 정한 기본값을 씁니다.
type Pick = { checked?: boolean; scope?: Scope };

// 도구를 찾을 폴더 목록과 양식의 이름표입니다.
const ROOT_TEXTS: RootTexts = {
  list: "도구를 찾을 폴더",
  field: "도구를 찾을 폴더",
  placeholder: "~/tools",
};

// 묶음을 보이는 순서입니다.
const GROUPS: readonly CandidateGroup[] = ["upgradable", "noRemote", "notTarget"];

// 제목 아래의 글입니다. 추천은 이 장비만 조사하므로, 다른 장비의 프로그램은 새 프로그램 양식에서 등록하게 알립니다.
const SUGGEST_NOTE =
  '추천은 이 장비에서 찾은 것입니다. 다른 장비의 프로그램은 "새 프로그램"에서 장비를 골라 등록하세요.';

// 후보 하나를 가리키는 글입니다. key는 종류마다 따로라(도구는 폴더, 그 밖은 이름) 종류를 붙입니다.
const rowKey = (c: ItemCandidate) => `${c.kind}/${c.key}`;
// 줄의 칸과 단추 이름에 쓰는 글입니다. 이름이 같은 다른 종류의 후보와 가려지게 종류를 앞에 붙입니다.
// 도구는 이름이 폴더 이름이라 다른 폴더의 같은 이름 도구와 겹칠 수 있어, 폴더도 뒤에 붙입니다.
const rowLabel = (c: ItemCandidate) => {
  const label = `${ITEM_KIND_LABEL[c.kind]} ${c.name}`;
  return c.kind === "tool" && c.path !== null ? `${label} ${c.path}` : label;
};
const rootQuery = (path: string) => `?path=${encodeURIComponent(path)}`;
const hiddenQuery = (c: ItemCandidate) =>
  `?kind=${encodeURIComponent(c.kind)}&key=${encodeURIComponent(c.key)}`;

// 고르는 칸이 있는 줄: 대상 아님과 숨긴 후보에는 없습니다.
const hasPick = (c: ItemCandidate) => c.group !== "notTarget" && !c.hidden;
// 고를 수 있는 줄: 고르는 칸이 있고, 등록할 수 없는 까닭이 없습니다.
const isPickable = (c: ItemCandidate) => hasPick(c) && c.cannotRegister === null;
// 목록에서 고를 수 있는 후보입니다. 목록을 새로 받으면 그 밖의 후보에 남은 고른 값과 거절된 까닭은 버립니다.
const selectableOf = (r: ItemSuggestionsResponse) => r.candidates.filter(isPickable);

// 항목 추천: 이 장비를 조사해 찾은 등록할 만한 항목을 묶음별로 보이고, 여러 개를 골라 한꺼번에 등록합니다.
// 추천 목록은 이 구역이 직접 불러옵니다. 처음 그려질 때, reloadKey가 바뀔 때(항목·프로젝트·장비가 바뀐 뒤), 이 구역에서 바꾼 뒤에 다시 불러옵니다.
export function ItemSuggestSection({
  roots,
  refresh,
  reportError,
  reloadKey,
}: {
  // 도구를 찾을 폴더 목록(설정에서 옵니다)
  roots: string[];
  // 설정을 다시 불러옵니다. (항목 추천은 이 구역이 스스로 다시 불러옵니다)
  refresh: () => Promise<void>;
  reportError: (e: unknown) => void;
  // 바뀌면 항목 추천을 다시 불러옵니다.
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
  } = useSuggestions<ItemSuggestionsResponse, ItemCandidate, Pick>({
    path: "/api/item-suggestions",
    keyOf: rowKey,
    selectableOf,
    refresh,
    reportError,
    reloadKey,
  });

  const candidates = data?.candidates ?? [];
  const groups = groupCandidates(candidates, showHidden);
  const shownGroups = GROUPS.filter((group) => groups[group].length > 0);
  const hiddenCount = candidates.filter((c) => c.hidden).length;
  // 숨긴 후보가 하나도 없으면 단추가 사라지므로, 보기도 함께 끕니다. (단추 없이 켜진 채로 남지 않게)
  if (showHidden && data !== null && hiddenCount === 0) setShowHidden(false);
  // 구분: 프로그램은 없고, 회사로 잠긴 후보는 회사, 그 밖은 고른 값이나 조사가 정한 기본값입니다.
  const scopeOf = (c: ItemCandidate): Scope | undefined => {
    if (c.kind === "program") return undefined;
    if (c.scopeLocked) return "company";
    return pickOf(c).scope ?? c.scope ?? "company";
  };
  const isChecked = (c: ItemCandidate) => !!pickOf(c).checked && isPickable(c);
  // 고른 줄을 보이는 순서대로 모읍니다. (대상 아님에는 고르는 칸이 없습니다)
  const selected = [...groups.upgradable, ...groups.noRemote].filter(isChecked);

  // 고른 후보를 줄 순서대로 하나씩 등록합니다. 거절된 줄은 까닭과 함께 고른 채로 남습니다.
  const registerChecked = () =>
    registerSelected(selected, (c) =>
      apiSend("POST", "/api/items", candidateRequest(c, scopeOf(c))),
    );

  function hide(c: ItemCandidate) {
    const body: HideItemRequest = { kind: c.kind, key: c.key };
    void run(() => apiSend("POST", "/api/item-suggest/hidden", body));
  }

  return (
    <section aria-labelledby={headingId} className="space-y-3">
      {/* 숨기기·다시 보기·폴더 빼기 뒤에 초점이 사라졌으면 초점을 받는 제목입니다. */}
      <h2
        id={headingId}
        ref={headingRef}
        tabIndex={-1}
        className="text-sm font-semibold outline-none"
      >
        항목 추천
      </h2>
      <p className="text-[13px] text-muted-foreground">{SUGGEST_NOTE}</p>
      <SuggestRoots
        roots={roots}
        texts={ROOT_TEXTS}
        endpoint="/api/item-suggest/roots"
        busy={busy}
        onChanged={changed}
        onRemove={(path) =>
          void run(() => apiSend("DELETE", `/api/item-suggest/roots${rootQuery(path)}`))
        }
        reportError={reportError}
      />
      {loadError && <AlertText>{loadError}</AlertText>}
      {data === null && loadError === null && <LoadingText />}
      {data &&
        (shownGroups.length === 0 ? (
          <EmptyState>추천할 항목이 없습니다</EmptyState>
        ) : (
          shownGroups.map((group) => (
            <CandidateGroupTable key={group} group={group} count={groups[group].length}>
              {groups[group].map((c) => (
                <ItemCandidateRow
                  key={rowKey(c)}
                  candidate={c}
                  checked={isChecked(c)}
                  scope={scopeOf(c)}
                  failure={failureOf(c)}
                  disabled={busy}
                  onCheck={(checked) => setPick(c, { checked })}
                  onScope={(scope) => setPick(c, { scope })}
                  onHide={() => hide(c)}
                  onShow={() =>
                    void run(() => apiSend("DELETE", `/api/item-suggest/hidden${hiddenQuery(c)}`))
                  }
                />
              ))}
            </CandidateGroupTable>
          ))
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
        {hiddenCount > 0 && (
          <Button
            className="ml-auto"
            aria-expanded={showHidden}
            onClick={() => setShowHidden((open) => !open)}
          >
            {showHidden ? "숨긴 후보 감추기" : `숨긴 후보 보기 (${hiddenCount})`}
          </Button>
        )}
      </div>
      {actionError && <AlertText>{actionError}</AlertText>}
      {/* 조사가 알린 것과 찾을 수 없는 폴더는 구역 아래에 회색 글로 보입니다. */}
      {data?.missingRoots.map((root) => (
        <p key={root} className="text-[13px] text-muted-foreground">
          폴더를 찾을 수 없습니다: {root}
        </p>
      ))}
      {data?.warnings.map((warning) => (
        <p key={warning} className="text-[13px] text-muted-foreground">
          {warning}
        </p>
      ))}
    </section>
  );
}

// 묶음 하나의 제목과 표입니다. 표의 이름은 제목입니다.
function CandidateGroupTable({
  group,
  count,
  children,
}: {
  group: CandidateGroup;
  count: number;
  children: ReactNode;
}) {
  const headingId = useId();
  return (
    <div className="space-y-2">
      <h3 id={headingId} className="text-[13px] font-semibold">
        {`${GROUP_LABEL[group]} (${count})`}
      </h3>
      <Table aria-labelledby={headingId}>
        <TableHeader>
          <TableRow>
            <TableHead>
              <span className="sr-only">고르기</span>
            </TableHead>
            <TableHead>종류</TableHead>
            <TableHead>이름</TableHead>
            <TableHead>구분</TableHead>
            <TableHead>
              <span className="sr-only">숨기기</span>
            </TableHead>
          </TableRow>
        </TableHeader>
        <TableBody>{children}</TableBody>
      </Table>
    </div>
  );
}

// 항목 추천 표의 한 줄입니다. 고른 상태와 구분 선택은 부모가 들고 있습니다.
function ItemCandidateRow({
  candidate: c,
  checked,
  scope,
  failure,
  disabled,
  onCheck,
  onScope,
  onHide,
  onShow,
}: {
  candidate: ItemCandidate;
  checked: boolean;
  // 보낼 구분입니다. 프로그램은 없습니다.
  scope: Scope | undefined;
  // 이 줄을 등록하다 서버가 거절한 까닭입니다.
  failure: string | undefined;
  disabled: boolean;
  onCheck: (checked: boolean) => void;
  onScope: (scope: Scope) => void;
  onHide: () => void;
  onShow: () => void;
}) {
  const label = rowLabel(c);
  return (
    <TableRow>
      <TableCell>
        {hasPick(c) && (
          <input
            type="checkbox"
            aria-label={`${label} 고르기`}
            checked={checked}
            disabled={disabled || !isPickable(c)}
            onChange={(e) => onCheck(e.target.checked)}
            className="size-4 accent-accent"
          />
        )}
      </TableCell>
      <TableCell>{ITEM_KIND_LABEL[c.kind]}</TableCell>
      {/* 이름 아래에 도구의 폴더·원격 주소·딸린 스킬 수와, 알아 둘 것·등록할 수 없는 까닭·거절된 까닭을 작게 보입니다. */}
      {/* origin이 아닌 원격과 견주는 도구는 원격 주소 앞에 그 원격 이름도 보입니다. (등록할 때 그 이름을 보냅니다) */}
      <TableCell className="whitespace-normal">
        <div className="flex flex-wrap items-center gap-1.5">
          <span className="font-medium">{c.name}</span>
          {c.hidden && <Badge>숨김</Badge>}
        </div>
        {c.kind === "tool" && (
          <>
            {c.path && (
              <div className="mt-0.5 text-xs break-all text-muted-foreground">{c.path}</div>
            )}
            {c.remoteName && c.remoteName !== DEFAULT_REMOTE && (
              <div className="mt-0.5 text-xs break-all text-muted-foreground">
                원격 {c.remoteName}
              </div>
            )}
            {c.remote && (
              <div className="mt-0.5 text-xs break-all text-muted-foreground">{c.remote}</div>
            )}
            {c.skills > 0 && (
              <div className="mt-0.5 text-xs text-muted-foreground">스킬 {c.skills}개</div>
            )}
          </>
        )}
        {c.note && <div className="mt-0.5 text-xs text-muted-foreground">{c.note}</div>}
        {c.cannotRegister && (
          <div className="mt-0.5 text-xs text-sev-urgent">{c.cannotRegister}</div>
        )}
        {failure && (
          <div role="alert" className="mt-0.5 text-xs break-words text-sev-urgent">
            {failure}
          </div>
        )}
      </TableCell>
      {/* 구분은 고를 수 있는 줄에만 있습니다. 프로그램은 없고, 회사로 잠긴 후보는 회사 글자만 보입니다. */}
      <TableCell>
        {isPickable(c) &&
          scope !== undefined &&
          (c.scopeLocked ? (
            <span>회사</span>
          ) : (
            <ScopeSelect
              aria-label={`${label} 구분`}
              value={scope}
              disabled={disabled}
              onChange={(e) => onScope(e.target.value as Scope)}
            />
          ))}
      </TableCell>
      {/* 두 단추는 key를 달리해 서로 다른 단추로 그립니다. 같은 단추를 고쳐 쓰면 누른 단추가 이름만 바뀐 채 초점을 쥐고 남아, */}
      {/* 끝난 뒤 초점이 구역 제목으로 가지 않습니다. (누른 단추는 사라지고, 초점이 사라졌으니 제목이 받습니다) */}
      <TableCell>
        {c.hidden ? (
          <Button
            key="show"
            size="sm"
            aria-label={`${label} 다시 보기`}
            disabled={disabled}
            onClick={onShow}
          >
            다시 보기
          </Button>
        ) : (
          <Button
            key="hide"
            size="sm"
            aria-label={`${label} 숨기기`}
            disabled={disabled}
            onClick={onHide}
          >
            숨기기
          </Button>
        )}
      </TableCell>
    </TableRow>
  );
}
