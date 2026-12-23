import { useId, useState, type FormEvent } from "react";
import { ApiError, apiSend, errorMessage } from "../../api";
import { Field } from "../../components/Field";
import { Button } from "../../components/ui/button";
import { Input } from "../../components/ui/input";
import { NAME_REQUIRED } from "../../lib/settings";
import { FormFooter, focusFirstInvalid, formClass } from "./FormParts";
import { useSubmit } from "./useSubmit";

// 개인 계정: 원격 주소의 주인이 여기 있는 저장소만 개인으로 등록할 수 있습니다.
// 더하거나 빼면 추천의 추정 구분이 바뀔 수 있으므로, refresh는 추천도 다시 불러와야 합니다.
export function IdentitySection({
  logins,
  refresh,
  reportError,
}: {
  logins: string[];
  refresh: () => Promise<void>;
  reportError: (e: unknown) => void;
}) {
  const headingId = useId();
  const [login, setLogin] = useState("");
  const [nameError, setNameError] = useState<string | undefined>();
  // 빼기를 거절당한 글입니다. (쓰고 있는 계정은 뺄 수 없습니다)
  const [removeError, setRemoveError] = useState<string | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);
  const { busy, serverError, submit, clearError } = useSubmit(refresh, reportError);

  async function onAdd(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    clearError();
    setRemoveError(null);
    const name = login.trim();
    if (name === "") {
      setNameError(NAME_REQUIRED);
      focusFirstInvalid(event.currentTarget, ["login"], { login: NAME_REQUIRED });
      return;
    }
    setNameError(undefined);
    await submit(
      () => apiSend("POST", "/api/identity/logins", { login: name }),
      () => setLogin(""),
    );
  }

  async function onRemove(name: string) {
    setRemoveError(null);
    clearError();
    setRemoving(name);
    try {
      await apiSend("DELETE", `/api/identity/logins/${encodeURIComponent(name)}`);
      await refresh();
    } catch (e) {
      if (e instanceof ApiError && e.status === 401) reportError(e);
      else setRemoveError(errorMessage(e));
    } finally {
      setRemoving(null);
    }
  }

  return (
    <section aria-labelledby={headingId} className="space-y-3">
      <h2 id={headingId} className="text-sm font-semibold">
        개인 계정
      </h2>
      <p className="text-[13px] text-muted-foreground">
        원격 주소의 주인이 여기 있는 저장소만 개인으로 등록할 수 있습니다.
      </p>
      {logins.length > 0 && (
        <ul aria-label="개인 계정 목록" className="flex flex-wrap gap-2">
          {logins.map((name) => (
            <li
              key={name}
              className="inline-flex items-center gap-1 rounded-md border border-border bg-surface py-0.5 pr-0.5 pl-2.5 text-[13px]"
            >
              {name}
              <Button
                size="sm"
                variant="ghost"
                aria-label={`개인 계정 빼기: ${name}`}
                disabled={removing !== null}
                onClick={() => void onRemove(name)}
              >
                빼기
              </Button>
            </li>
          ))}
        </ul>
      )}
      {removeError && (
        <p role="alert" className="text-[13px] break-words text-sev-urgent">
          {removeError}
        </p>
      )}
      <form onSubmit={(event) => void onAdd(event)} noValidate className={formClass}>
        <Field label="개인 계정 이름" error={nameError}>
          <Input
            value={login}
            onChange={(e) => setLogin(e.target.value)}
            placeholder="demo"
            name="login"
          />
        </Field>
        <FormFooter busy={busy} serverError={serverError} label="더하기" />
      </form>
    </section>
  );
}
