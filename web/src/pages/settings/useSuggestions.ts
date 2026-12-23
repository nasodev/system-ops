// 추천 구역(프로젝트 추천, 항목 추천)이 함께 쓰는 목록 읽기와 한꺼번에 등록하기입니다.
// 목록은 구역이 직접 불러옵니다. 처음 그려질 때, reloadKey가 바뀔 때, 구역에서 바꾼 뒤(changed, run, registerSelected)에 다시 불러옵니다.
import { useCallback, useEffect, useRef, useState } from "react";
import { ApiError, apiGet, errorMessage } from "../../api";

// 기록에서 keep에 있는 열쇠만 남깁니다. 버릴 것이 없으면 그 기록을 그대로 돌려줍니다.
function onlyKeys<V>(record: Record<string, V>, keep: ReadonlySet<string>): Record<string, V> {
  const keys = Object.keys(record);
  if (keys.every((key) => keep.has(key))) return record;
  return Object.fromEntries(keys.filter((key) => keep.has(key)).map((key) => [key, record[key]]));
}

// 초점이 사라졌는지 봅니다. 초점을 가진 것이 없거나(null, body), 초점을 가졌던 요소가 문서에서 빠졌으면 사라진 것입니다.
function focusLost(): boolean {
  const active = document.activeElement;
  return active === null || active === document.body || !active.isConnected;
}

// R: 목록 응답, C: 후보 한 줄, P: 사용자가 줄마다 바꾼 값입니다. 건드리지 않은 칸은 없으므로 P의 칸은 모두 생략할 수 있습니다.
// keyOf와 selectableOf는 그릴 때마다 새로 만들지 않는 함수(모듈 수준)를 넘깁니다. 바뀌면 목록을 다시 불러옵니다.
export function useSuggestions<R, C, P extends object>({
  path,
  keyOf,
  selectableOf,
  refresh,
  reportError,
  reloadKey,
}: {
  // 목록을 읽는 주소입니다.
  path: string;
  // 후보 하나를 가리키는 글입니다. 줄마다 바꾼 값과 거절된 까닭을 이 글로 둡니다.
  keyOf: (c: C) => string;
  // 목록에서 고를 수 있는 후보입니다. (숨긴 후보, 등록할 수 없는 후보는 빠집니다)
  // 목록을 새로 받으면 여기에 없는 후보의 바꾼 값(고른 표시, 구분, 원격)과 거절된 까닭을 버립니다.
  // 그래서 숨겼다 다시 보인 후보, 없어졌다 돌아온 후보는 고르지 않은 채로 돌아옵니다.
  selectableOf: (data: R) => readonly C[];
  // 설정을 다시 불러옵니다. (목록은 이 훅이 스스로 다시 불러옵니다)
  refresh: () => Promise<void>;
  reportError: (e: unknown) => void;
  // 바뀌면 목록을 다시 불러옵니다.
  reloadKey: number;
}) {
  const [data, setData] = useState<R | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [picks, setPicks] = useState<Record<string, Partial<P>>>({});
  const [failures, setFailures] = useState<Record<string, string>>({});
  const [busy, setBusy] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  // 가장 나중에 보낸 읽기의 번호입니다. 앞서 보낸 읽기가 늦게 도착해도 덮어쓰지 않게 합니다.
  const latest = useRef(0);
  // 구역 제목입니다. 구역이 제목에 달고(tabIndex={-1}), run이 끝났을 때 초점이 사라졌으면 초점을 받습니다.
  const headingRef = useRef<HTMLHeadingElement>(null);
  // run이 끝난 횟수입니다. 다시 불러온 목록이 그려진 뒤에 초점을 살피도록 효과에 알립니다.
  const [settled, setSettled] = useState(0);

  // 상태는 응답이 온 뒤(then 안)에서만 바꿉니다. 효과 본문에서 바로 바꾸면 화면을 한 번 더 그리게 됩니다.
  const load = useCallback((): Promise<void> => {
    const mine = ++latest.current;
    return apiGet<R>(path).then(
      (next) => {
        if (mine !== latest.current) return;
        setData(next);
        setLoadError(null);
        // 새 목록에서 고를 수 없게 된 후보(없어짐, 숨김, 등록할 수 없게 됨)의 바꾼 값과 거절된 까닭을 버립니다.
        const keep = new Set(selectableOf(next).map(keyOf));
        setPicks((current) => onlyKeys(current, keep));
        setFailures((current) => onlyKeys(current, keep));
      },
      (e: unknown) => {
        if (mine !== latest.current) return;
        if (e instanceof ApiError && e.status === 401) reportError(e);
        else setLoadError(errorMessage(e));
      },
    );
  }, [path, keyOf, selectableOf, reportError]);

  // 처음 그려질 때와 reloadKey가 바뀔 때마다 돕니다. (넘긴 함수가 모듈 수준이면 load는 바뀌지 않습니다)
  useEffect(() => {
    void load();
  }, [load, reloadKey]);

  const changed = useCallback(async () => {
    await refresh();
    await load();
  }, [refresh, load]);

  // run이 끝나 다시 불러온 목록이 그려진 뒤에 돕니다. 초점이 사라졌을 때만 구역 제목으로 옮깁니다.
  // 그리기 전에 살피면 누른 단추가 아직 남아 있어, 곧 줄과 함께 사라질 단추를 초점이 있는 곳으로 잘못 봅니다.
  // 화면은 제목 쪽으로 움직이지 않습니다(preventScroll). 긴 목록 아래쪽 줄을 숨길 때마다 위로 올라가지 않게 합니다.
  useEffect(() => {
    if (settled > 0 && focusLost()) headingRef.current?.focus({ preventScroll: true });
  }, [settled]);

  const pickOf = (c: C): Partial<P> => picks[keyOf(c)] ?? {};
  // 이 줄을 등록하다 서버가 거절한 까닭입니다.
  const failureOf = (c: C): string | undefined => failures[keyOf(c)];

  function setPick(c: C, change: Partial<P>) {
    const key = keyOf(c);
    setPicks((current) => ({ ...current, [key]: { ...current[key], ...change } }));
  }

  // 한 번의 동작(숨기기, 다시 보기, 폴더 빼기)을 돌립니다. 거절되면 그 글을 보이고 목록은 그대로 두며, 초점도 옮기지 않습니다.
  // 끝나면 다시 불러온 목록이 그려진 뒤, 초점이 사라졌을 때만 구역 제목(headingRef)으로 초점을 옮깁니다. (위의 효과)
  // 누른 단추는 보통 줄이나 폴더와 함께 사라지므로, 그대로 두면 초점이 body로 떨어집니다.
  // 다시 불러오는 동안(조사가 오래 걸릴 수 있습니다) 사용자가 다른 칸이나 대화상자로 옮겨 갔으면 초점을 그대로 둡니다.
  async function run(work: () => Promise<unknown>) {
    setBusy(true);
    setActionError(null);
    try {
      await work();
      await changed();
      setSettled((count) => count + 1);
    } catch (e) {
      if (e instanceof ApiError && e.status === 401) reportError(e);
      else setActionError(errorMessage(e));
    } finally {
      setBusy(false);
    }
  }

  // 고른 후보를 받은 순서대로 send로 하나씩 등록합니다. 거절돼도 멈추지 않고, 거절된 줄은 까닭과 함께 고른 채로 남깁니다.
  async function registerSelected(selected: readonly C[], send: (c: C) => Promise<unknown>) {
    setBusy(true);
    setActionError(null);
    const refused: Record<string, string> = {};
    const done: string[] = [];
    try {
      for (const c of selected) {
        try {
          await send(c);
          done.push(keyOf(c));
        } catch (e) {
          // 토큰 문제는 줄의 일이 아니라 화면 전체의 일이므로, 더 보내지 않고 위로 넘깁니다.
          if (e instanceof ApiError && e.status === 401) {
            reportError(e);
            break;
          }
          refused[keyOf(c)] = errorMessage(e);
        }
      }
    } finally {
      setFailures(refused);
      setPicks((current) => {
        const next = { ...current };
        for (const key of done) delete next[key];
        return next;
      });
      await changed();
      setBusy(false);
    }
  }

  return {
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
  };
}
