// 프로그램 표의 `올리기` 단추와 확인 창, 그 아래의 한 줄입니다. 보일지와 글은 `lib/update.ts`가 정하고,
// 상태는 받은 `UpdatesApi`를 그리기만 합니다.
// 이 파일은 programParts.tsx에 가져와지므로 programParts.tsx에서는 타입만 가져옵니다. 줄 글의 class는
// 아무것도 가져오지 않는 lineClasses.ts에서 가져와 모듈 고리가 없습니다.
import { useState } from "react";
import { Button } from "../components/ui/button";
import { Dialog } from "../components/ui/dialog";
import { Spinner } from "../components/ui/spinner";
import type { ProgramRow } from "../lib/programs";
import {
  CONFIRM_TITLE,
  OTHER_RUNNING_TITLE,
  RUNNING_TEXT,
  UPDATE_LABEL,
  WAIT_CHECK_TITLE,
  hasUpdateLine,
  showsUpdateButton,
  updateConfirm,
  updateKey,
  type UpdateNote,
  type UpdatesApi,
} from "../lib/update";
import { BLOCKED_CLASS, ERROR_CLASS, LINE_CLASS } from "./lineClasses";
import type { TableUpdates } from "./programParts";

// 진행 줄과 꾸밈 없는 결과 줄의 글입니다. 탭 내용의 회색 글 한 줄에서 칸의 whitespace-nowrap을 풀어,
// 긴 글이 낱말 사이에서 줄을 바꾸고 표를 옆으로 밀지 않습니다.
const NOTE_LINE = `${LINE_CLASS} break-keep whitespace-normal`;

// 결과·오류 글의 꼴마다 그리는 class입니다. `하지 못함`은 `실패`와 색이 달라 보입니다(설계 7.6).
const TONE_CLASS: Record<UpdateNote["tone"], string> = {
  plain: NOTE_LINE,
  blocked: BLOCKED_CLASS,
  error: ERROR_CLASS,
};

// 업데이트 방식의 첫 줄 끝의 `올리기` 단추와 그 확인 창입니다. showsUpdateButton이 거짓이면 그리지 않습니다.
export function UpdateButton({
  row,
  dimmed,
  updating,
}: {
  // 표의 줄 하나입니다. row.update가 단추의 조건 1~3과 그 장비입니다.
  row: ProgramRow;
  // 흐리게 그린 표인지입니다(조건 4).
  dimmed: boolean;
  // 화면 상태의 올리기, 표의 장비, 점검이 도는지입니다.
  updating: TableUpdates;
}) {
  const [open, setOpen] = useState(false);
  const { updates, checking } = updating;
  if (row.update === null || !showsUpdateButton(row, dimmed, updates)) {
    // 그리지 않는 동안 확인 창을 닫아, 조건이 돌아와도 단추를 다시 누르기 전에는 창이 뜨지 않습니다.
    // (그리는 중에 상태를 바꾸면 React가 이 컴포넌트를 곧바로 다시 그립니다. 효과를 거치지 않습니다)
    if (open) setOpen(false);
    return null;
  }
  const device = row.update.device;
  const running = updates.running === updateKey(device, row.name);
  // 다른 올리기가 돌거나 따라가는 중이면 그 글이 먼저이고, 그다음이 점검입니다. 도는 줄은 끄지 않습니다.
  const title = running
    ? undefined
    : updates.busy
      ? OTHER_RUNNING_TITLE
      : checking
        ? WAIT_CHECK_TITLE
        : undefined;
  const confirm = updateConfirm(row, updating.device);
  return (
    <>
      {/* 도는 줄은 disabled가 아니라 aria-disabled로 막습니다. disabled로 막으면 브라우저가 누른 단추에서 초점을 거둬
          (body로 떨어집니다) 키보드로 쓰는 사람이 화면 맨 위로 돌아갑니다. 다시 누르는 것은 onClick에서 버립니다.
          다른 올리기나 점검이 도는 동안은 누르기 전부터 꺼 두는 것이라 disabled입니다. */}
      <Button
        size="sm"
        aria-label={`${row.name} ${UPDATE_LABEL}`}
        disabled={title !== undefined}
        aria-disabled={running}
        className="aria-disabled:cursor-not-allowed aria-disabled:opacity-55"
        title={title}
        onClick={() => {
          if (running) return;
          setOpen(true);
        }}
      >
        {running && <Spinner />}
        {UPDATE_LABEL}
      </Button>
      <Dialog
        open={open}
        onClose={() => setOpen(false)}
        title={CONFIRM_TITLE}
        description={confirm.lead}
        footer={
          <>
            <Button onClick={() => setOpen(false)}>취소</Button>
            <Button
              variant="primary"
              onClick={() => {
                setOpen(false);
                void updates.run({ device, kind: "program", name: row.name });
              }}
            >
              {UPDATE_LABEL}
            </Button>
          </>
        }
      >
        <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-[13px]">
          {confirm.rows.map(([label, value]) => (
            <div key={label} className="contents">
              <dt className="text-muted-foreground">{label}</dt>
              <dd>{value}</dd>
            </div>
          ))}
        </dl>
        <p className="mt-3 text-[13px]">{confirm.ending}</p>
      </Dialog>
    </>
  );
}

// 업데이트 방식의 첫 줄 아래의 한 줄입니다. 그 줄이 도는 중이면 진행 줄, 남은 결과·오류 글이 있으면 그 글, 없으면 그리지 않습니다.
// 단추의 조건과 상관없이 그립니다(조건이 사라져도 도는 줄과 결과는 남습니다). 열쇠는 표의 장비 이름으로 짓습니다.
export function UpdateLine({
  row,
  device,
  updates,
}: {
  // 표의 줄 하나입니다.
  row: ProgramRow;
  // 그 표의 장비 이름입니다.
  device: string;
  // 화면 상태의 올리기입니다.
  updates: UpdatesApi;
}) {
  const key = updateKey(device, row.name);
  // 그릴지는 칸의 `—`와 같은 hasUpdateLine이 정합니다.
  if (!hasUpdateLine(updates, key)) return null;
  if (updates.running === key) return <p className={NOTE_LINE}>{RUNNING_TEXT}</p>;
  const note = updates.notes.get(key);
  if (note === undefined) return null;
  return (
    <p role={note.role} className={TONE_CLASS[note.tone]}>
      {note.text}
    </p>
  );
}
