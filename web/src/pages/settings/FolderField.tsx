import { createContext, use, useState } from "react";
import { ApiError, apiSend, errorMessage, type PickFolderRequest } from "../../api";
import { Field } from "../../components/Field";
import { Button } from "../../components/ui/button";
import { Input } from "../../components/ui/input";
import { Spinner } from "../../components/ui/spinner";
import type { PickFolderResponse } from "../../types";

// 화면 서버가 폴더 고르는 창을 열 수 있는지입니다. (설정 응답의 folderPicker) SettingsPage가 넣고, FolderField가 꺼냅니다.
// 넣어 주지 않은 곳에서는 false라서 단추가 보이지 않습니다.
export const FolderPickerContext = createContext(false);

const PICKING_NOTE =
  "system-ops ui를 켠 맥에 폴더 고르는 창을 열었습니다. 보이지 않으면 다른 창 뒤를 보세요";

// 폴더를 적는 칸입니다. 서버가 창을 열 수 있으면 칸 옆에 "폴더 고르기" 단추가 붙습니다.
// 단추는 화면 서버가 도는 맥의 폴더 고르는 창을 열고, 고른 폴더를 칸에 넣습니다. 보내지는 않습니다. (등록은 양식의 단추가 합니다)
export function FolderField({
  label,
  error,
  value,
  onChange,
  placeholder,
  reportError,
}: {
  label: string;
  error?: string;
  value: string;
  // 창의 답은 단추를 누른 때 그린 onChange를 부릅니다. (길게는 3분 뒤입니다)
  // 그래서 set 함수를 그대로 넘기거나 "지금 값 => 새 값" 꼴로 고쳐야 합니다.
  // 그릴 때 잡아 둔 값으로 새 값을 지으면 그 사이에 고친 다른 칸이 옛 값으로 돌아갑니다.
  onChange: (path: string) => void;
  placeholder?: string;
  reportError: (e: unknown) => void;
}) {
  const canPick = use(FolderPickerContext);
  const [picking, setPicking] = useState(false);
  const [pickError, setPickError] = useState<string | null>(null);

  async function pick() {
    setPicking(true);
    setPickError(null);
    try {
      const body: PickFolderRequest = { start: value };
      const answer = await apiSend<PickFolderResponse>("POST", "/api/pick-folder", body);
      // 창에서 취소하면 path가 null입니다. 칸은 그대로 둡니다.
      if (answer.path !== null) onChange(answer.path);
    } catch (e) {
      // 401(토큰 문제)은 화면 전체의 일이라 위쪽으로 넘깁니다. (useSubmit과 같습니다)
      if (e instanceof ApiError && e.status === 401) reportError(e);
      else setPickError(errorMessage(e));
    } finally {
      setPicking(false);
    }
  }

  return (
    <div className="flex min-w-0 flex-col gap-1">
      <Field
        label={label}
        error={error}
        action={
          canPick && (
            // 창이 열려 있는 동안 disabled가 아니라 aria-disabled로 막습니다. disabled로 막으면 브라우저가 누른 단추에서
            // 초점을 거둬(body로 떨어집니다) 수정 대화상자의 Esc가 듣지 않습니다. 다시 누르는 것은 onClick에서 막습니다.
            <Button
              aria-label={`${label} 고르기`}
              aria-disabled={picking}
              className="aria-disabled:cursor-not-allowed aria-disabled:opacity-55"
              onClick={() => {
                if (!picking) void pick();
              }}
            >
              {picking && <Spinner />}
              폴더 고르기
            </Button>
          )
        }
      >
        <Input
          value={value}
          onChange={(e) => onChange(e.target.value)}
          placeholder={placeholder}
          name="path"
        />
      </Field>
      {picking && (
        <p role="status" className="text-xs text-muted-foreground">
          {PICKING_NOTE}
        </p>
      )}
      {pickError && (
        <p role="alert" className="text-xs break-words text-sev-urgent">
          {pickError}
        </p>
      )}
    </div>
  );
}
