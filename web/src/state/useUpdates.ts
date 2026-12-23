// 화면의 올리기 상태입니다. useReports 안에서 불려 탭과 메뉴를 옮겨도 남습니다. 점검의 exclusive와 따로 둡니다.
// 결과는 서버가 기억하지 않으므로 이 탭이 받은 것만 줄마다 남습니다.
import { useCallback, useRef, useState } from "react";
import { apiGet, apiUpdate, type UpdateRequest } from "../api";
import {
  DISCONNECTED_NOTICE,
  UPDATING_NOTICE,
  updateKey,
  updateNote,
  type UpdateNote,
  type UpdatesApi,
} from "../lib/update";
import type { StatusResponse } from "../types";
import { MAX_STATUS_FAILURES, POLL_MS, isUnauthorized, sleep } from "./polling";

// useReports가 넘기는 것입니다.
export type UpdatesHost = {
  // 화면이 붙어 있는지입니다. 떨어졌으면 상태 묻기를 멈춥니다.
  alive: { readonly current: boolean };
  // 설정·보고서·상태를 다시 읽습니다. 실패하면 null
  reload: () => Promise<StatusResponse | null>;
  // 401: 토큰 화면으로
  unauthorized: () => void;
  // 띠를 지금 값에서 고친다
  setNotice: (change: (now: string | null) => string | null) => void;
  // 이 탭의 점검이 돌거나 따라가는 중
  checkBusy: () => boolean;
};

// 올리기가 끝나기를 기다린 끝입니다. gone은 화면이 떨어진 것입니다.
type UpdateEnd = "ended" | "unauthorized" | "disconnected" | "gone";

// POLL_MS마다 상태를 묻고, 올리는 중이 아니면 끝납니다. 물을 때마다 onPoll을 부릅니다.
// 401은 다시 물어도 낫지 않아 곧바로 끝나고, 연달아 MAX_STATUS_FAILURES번 실패하면 끊긴 것으로 끝납니다.
// (useReports의 followRunningCheck와 같은 꼴입니다)
async function waitForUpdateEnd(host: UpdatesHost, onPoll: () => void): Promise<UpdateEnd> {
  let failures = 0;
  for (;;) {
    await sleep(POLL_MS);
    if (!host.alive.current) return "gone";
    onPoll();
    let next: StatusResponse;
    try {
      next = await apiGet<StatusResponse>("/api/status");
    } catch (e) {
      if (isUnauthorized(e)) return "unauthorized";
      failures += 1;
      if (failures >= MAX_STATUS_FAILURES) return "disconnected";
      continue;
    }
    failures = 0;
    if (!next.updating) return "ended";
  }
}

// 상태를 한 번 묻고 올리는 중인지 돌려줍니다. 401이면 unauthorized이고, 그 밖의 실패는 올리는 중이 아닌 것으로 봅니다.
async function updatingNow(): Promise<boolean | "unauthorized"> {
  try {
    return (await apiGet<StatusResponse>("/api/status")).updating;
  } catch (e) {
    return isUnauthorized(e) ? "unauthorized" : false;
  }
}

// 다른 곳에서 시작한 올리기를 끝날 때까지 따라갑니다. 띠가 비었으면 올리기의 띠를 걸고, 물을 때마다 다시 겁니다
// (점검의 띠가 먼저 있다가 내려가면 그다음 물음에 올라옵니다). 띠는 제 글일 때만 내립니다.
// 끝나면 다시 읽은 뒤에 following을 꺼서, 자동 점검이 새 상태로 정하게 합니다.
async function followUpdate(host: UpdatesHost, setFollowing: (following: boolean) => void) {
  setFollowing(true);
  const raise = () => host.setNotice((now) => now ?? UPDATING_NOTICE);
  const lower = () => host.setNotice((now) => (now === UPDATING_NOTICE ? null : now));
  raise();
  try {
    const end = await waitForUpdateEnd(host, raise);
    if (end === "ended") {
      lower();
      await host.reload();
    } else if (end === "unauthorized") {
      lower();
      host.unauthorized();
    } else if (end === "disconnected") {
      host.setNotice(() => DISCONNECTED_NOTICE);
    }
  } finally {
    setFollowing(false);
  }
}

// 열쇠 하나의 글을 바꾸거나(note) 지운(undefined) 새 표를 돌려줍니다.
function withNote(
  notes: ReadonlyMap<string, UpdateNote>,
  key: string,
  note: UpdateNote | undefined,
): ReadonlyMap<string, UpdateNote> {
  const next = new Map(notes);
  if (note === undefined) {
    next.delete(key);
  } else {
    next.set(key, note);
  }
  return next;
}

export function useUpdates(
  host: UpdatesHost,
): UpdatesApi & { follow: () => Promise<void>; clear: () => void } {
  const [running, setRunning] = useState<string | null>(null);
  const [following, setFollowing] = useState(false);
  const [notes, setNotes] = useState<ReadonlyMap<string, UpdateNote>>(() => new Map());
  // 요청 하나나 따라가기 하나가 끝날 때까지 참입니다. 겹친 누름과 겹친 따라가기를 버립니다.
  const busy = useRef(false);

  const run = useCallback(
    async (target: UpdateRequest) => {
      if (busy.current || host.checkBusy()) return;
      busy.current = true;
      const key = updateKey(target.device, target.name);
      const leave = (note: UpdateNote) => setNotes((now) => withNote(now, key, note));
      setRunning(key);
      setNotes((now) => withNote(now, key, undefined));
      try {
        const outcome = await apiUpdate(target);
        if (outcome.kind === "lost") {
          // 요청이 이미 닿아 장비에서 돌고 있을 수 있어, 연결 오류 글을 보이지 않고 상태를 따라갑니다.
          const end = await waitForUpdateEnd(host, () => {});
          if (end === "gone") return;
          setRunning(null);
          if (end === "ended") {
            leave(updateNote(outcome));
            await host.reload();
          } else if (end === "unauthorized") {
            host.unauthorized();
          } else {
            // 설정을 다시 읽지 못하면 표가 비어 줄의 글이 보이지 않으므로 띠에 겁니다.
            host.setNotice(() => DISCONNECTED_NOTICE);
          }
          return;
        }
        if (outcome.kind === "refused" && outcome.status === 401) {
          setRunning(null);
          host.unauthorized();
          return;
        }
        leave(updateNote(outcome));
        if (outcome.kind === "refused" && outcome.status === 409) {
          // 이 길의 409는 셋이라(올리는 중, 점검 잠금, 오프라인) 글로 가르지 않고 상태를 한 번 묻습니다.
          const updating = await updatingNow();
          setRunning(null);
          if (updating === "unauthorized") {
            host.unauthorized();
            return;
          }
          if (updating) {
            await followUpdate(host, setFollowing);
            return;
          }
        } else {
          setRunning(null);
        }
        await host.reload();
      } finally {
        busy.current = false;
      }
    },
    [host],
  );

  const follow = useCallback(async () => {
    if (busy.current) return;
    busy.current = true;
    try {
      await followUpdate(host, setFollowing);
    } finally {
      busy.current = false;
    }
  }, [host]);

  const clear = useCallback(() => setNotes(new Map()), []);

  return {
    running,
    following,
    busy: running !== null || following,
    notes,
    run,
    follow,
    clear,
  };
}
