import { Badge } from "../../components/ui/badge";
import { Button } from "../../components/ui/button";
import { Select } from "../../components/ui/select";
import { TableCell, TableRow } from "../../components/ui/table";
import type { CandidateView, Scope } from "../../types";
import { ScopeSelect } from "./FormParts";
import { NO_REMOTE } from "./texts";

// 이 후보를 고를 수 있는지: 등록할 수 없는 후보와, 원격을 골라야 하는데 아직 안 고른 후보는 못 고릅니다.
export function isPickable(candidate: CandidateView, remoteName: string): boolean {
  if (candidate.cannotRegister) return false;
  return candidate.remoteChoices.length === 0 || remoteName !== "";
}

// 추천 표의 한 줄입니다. 고른 상태와 구분·원격 선택은 부모가 들고 있습니다.
export function CandidateRow({
  candidate,
  checked,
  scope,
  remoteName,
  failure,
  disabled,
  onCheck,
  onScope,
  onRemote,
  onHide,
}: {
  candidate: CandidateView;
  checked: boolean;
  scope: Scope;
  remoteName: string;
  // 이 줄을 등록하다 서버가 거절한 까닭입니다.
  failure: string | undefined;
  disabled: boolean;
  onCheck: (checked: boolean) => void;
  onScope: (scope: Scope) => void;
  onRemote: (remoteName: string) => void;
  onHide: () => void;
}) {
  const { name } = candidate;
  const blocked = candidate.cannotRegister !== null;
  return (
    <TableRow>
      <TableCell>
        {!blocked && (
          <input
            type="checkbox"
            aria-label={`${name} 고르기`}
            checked={checked}
            disabled={disabled || !isPickable(candidate, remoteName)}
            onChange={(e) => onCheck(e.target.checked)}
            className="size-4 accent-accent"
          />
        )}
      </TableCell>
      {/* 이름 아래에 폴더를 작게 보입니다. 이름이 같은 후보도 폴더로 가려 볼 수 있습니다. */}
      <TableCell>
        <div className="font-medium">{name}</div>
        <div className="mt-0.5 text-xs break-all whitespace-normal text-muted-foreground">
          {candidate.path}
        </div>
      </TableCell>
      <TableCell>
        {!blocked && (
          <ScopeSelect
            aria-label={`${name} 구분`}
            value={scope}
            disabled={disabled}
            onChange={(e) => onScope(e.target.value as Scope)}
          />
        )}
      </TableCell>
      <TableCell className="whitespace-normal">
        {candidate.remoteChoices.length > 0 ? (
          <Select
            aria-label={`${name} 원격 고르기`}
            value={remoteName}
            disabled={disabled}
            onChange={(e) => onRemote(e.target.value)}
          >
            <option value="">원격을 고르세요</option>
            {candidate.remoteChoices.map((choice) => (
              <option key={choice.name} value={choice.name} title={choice.url}>
                {choice.name}
              </option>
            ))}
          </Select>
        ) : (
          <span className="break-all">{candidate.remote ?? NO_REMOTE}</span>
        )}
        {candidate.subdir && (
          <div className="mt-0.5 text-xs text-muted-foreground">하위 폴더: {candidate.subdir}</div>
        )}
        {candidate.cannotRegister && (
          <div className="mt-0.5 text-xs text-sev-urgent">{candidate.cannotRegister}</div>
        )}
        {!candidate.cannotRegister && candidate.sameRepoAs && (
          <div className="mt-0.5 text-xs text-muted-foreground">
            같은 저장소가 이미 등록돼 있습니다: {candidate.sameRepoAs}
          </div>
        )}
        {failure && (
          <div role="alert" className="mt-0.5 text-xs break-words text-sev-urgent">
            {failure}
          </div>
        )}
      </TableCell>
      <TableCell>
        <span className="flex flex-wrap gap-1">
          {candidate.stack.map((stack) => (
            <Badge key={stack}>{stack}</Badge>
          ))}
        </span>
      </TableCell>
      <TableCell>
        <Button size="sm" aria-label={`${name} 숨기기`} disabled={disabled} onClick={onHide}>
          숨기기
        </Button>
      </TableCell>
    </TableRow>
  );
}

// 숨긴 후보 한 줄입니다.
export function HiddenRow({
  candidate,
  disabled,
  onShow,
}: {
  candidate: CandidateView;
  disabled: boolean;
  onShow: () => void;
}) {
  return (
    <li className="flex flex-wrap items-center gap-2 text-[13px]">
      <span className="font-medium">{candidate.name}</span>
      <span className="text-muted-foreground">{candidate.path}</span>
      <Button
        size="sm"
        aria-label={`${candidate.name} 다시 보이기`}
        disabled={disabled}
        onClick={onShow}
      >
        다시 보이기
      </Button>
    </li>
  );
}
