// 추가 양식이 서버로 보내는 동안의 상태(보내는 중, 서버 오류 문구)를 다룹니다.
import { useState } from "react";
import { ApiError, errorMessage } from "../../api";

export function useSubmit(refresh: () => Promise<void>, reportError: (e: unknown) => void) {
  const [busy, setBusy] = useState(false);
  const [serverError, setServerError] = useState<string | null>(null);

  // send가 성공하면 그 답을 onSuccess(양식 비우기, 답의 돌린 수 알리기)에 넘기고 설정을 다시 불러옵니다. 성공했는지 돌려줍니다.
  // 답을 쓰지 않는 onSuccess는 인자를 받지 않아도 됩니다.
  // 실패하면 서버의 한국어 문구를 양식 아래에 보이고, 양식 값은 그대로 둡니다.
  // 401(토큰 문제)만은 양식의 일이 아니라 화면 전체의 일이라 위쪽으로 넘깁니다.
  async function submit<T>(
    send: () => Promise<T>,
    onSuccess: (result: T) => void,
  ): Promise<boolean> {
    setBusy(true);
    setServerError(null);
    try {
      const result = await send();
      onSuccess(result);
      await refresh();
      return true;
    } catch (e) {
      if (e instanceof ApiError && e.status === 401) reportError(e);
      else setServerError(errorMessage(e));
      return false;
    } finally {
      setBusy(false);
    }
  }

  // 새로 보내려 할 때(화면 검사에서 멈추더라도) 지난 서버 오류 문구는 지웁니다.
  const clearError = () => setServerError(null);

  return { busy, serverError, submit, clearError };
}
