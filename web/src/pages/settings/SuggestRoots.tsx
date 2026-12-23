import { useState, type FormEvent } from "react";
import { apiSend } from "../../api";
import { Button } from "../../components/ui/button";
import { FOLDER_REQUIRED } from "../../lib/settings";
import { FolderField } from "./FolderField";
import { FormFooter } from "./FormParts";
import { useSubmit } from "./useSubmit";

// 폴더 목록과 양식의 이름표입니다. list는 목록 앞 글(뒤에 ":"가 붙습니다)과 빼기 단추 이름에, field는 더하는 칸의 이름표에 씁니다.
export type RootTexts = { list: string; field: string; placeholder: string };

// 추천이 훑는 폴더의 목록과, 폴더를 더하는 작은 양식입니다. 프로젝트 추천과 항목 추천이 이름표와 주소만 바꿔 함께 씁니다.
export function SuggestRoots({
  roots,
  texts,
  endpoint,
  busy,
  onChanged,
  onRemove,
  reportError,
}: {
  roots: string[];
  texts: RootTexts;
  // 폴더를 더하는 POST의 주소입니다.
  endpoint: string;
  // 다른 동작이 돌고 있으면 빼기를 막습니다.
  busy: boolean;
  // 더한 뒤 설정과 추천을 다시 불러옵니다.
  onChanged: () => Promise<void>;
  onRemove: (path: string) => void;
  reportError: (e: unknown) => void;
}) {
  const [adding, setAdding] = useState(false);
  const [path, setPath] = useState("");
  const [pathError, setPathError] = useState<string | undefined>();
  const { busy: sending, serverError, submit, clearError } = useSubmit(onChanged, reportError);

  async function onSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    clearError();
    const folder = path.trim();
    if (folder === "") {
      setPathError(FOLDER_REQUIRED);
      event.currentTarget.querySelector("input")?.focus();
      return;
    }
    setPathError(undefined);
    await submit(
      () => apiSend("POST", endpoint, { path: folder }),
      () => {
        setPath("");
        setAdding(false);
      },
    );
  }

  return (
    <div className="space-y-2">
      <div className="flex flex-wrap items-center gap-2 text-[13px]">
        <span className="text-muted-foreground">{texts.list}:</span>
        {roots.map((root) => (
          <span
            key={root}
            className="inline-flex items-center gap-1 rounded-md border border-border bg-surface py-0.5 pr-0.5 pl-2.5"
          >
            {root}
            <Button
              size="sm"
              variant="ghost"
              aria-label={`${texts.list} 빼기: ${root}`}
              disabled={busy}
              onClick={() => onRemove(root)}
            >
              빼기
            </Button>
          </span>
        ))}
        <Button size="sm" aria-expanded={adding} onClick={() => setAdding((open) => !open)}>
          폴더 더하기
        </Button>
      </div>
      {adding && (
        <form
          onSubmit={(event) => void onSubmit(event)}
          noValidate
          className="max-w-md space-y-2 rounded-lg border border-border bg-surface p-3"
        >
          <FolderField
            label={texts.field}
            error={pathError}
            value={path}
            onChange={setPath}
            placeholder={texts.placeholder}
            reportError={reportError}
          />
          <FormFooter busy={sending} serverError={serverError} label="더하기" />
        </form>
      )}
    </div>
  );
}
