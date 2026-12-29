import { useState, type FormEvent } from "react";
import { apiSend } from "../../api";
import { CopyCommand } from "../../components/CopyCommand";
import { Field } from "../../components/Field";
import { Button } from "../../components/ui/button";
import { Dialog } from "../../components/ui/dialog";
import { Input } from "../../components/ui/input";
import {
  ITEM_KIND_LABEL,
  itemEditErrors,
  itemEditRequest,
  itemEditValuesOf,
  itemQuery,
  opinionLabel,
  sourceHint,
  type ItemEditErrors,
  type ItemEditValues,
} from "../../lib/items";
import type { ItemSaved, ItemView, KnownSourceView, Scope } from "../../types";
import { FolderField } from "./FolderField";
import { FormFooter, ScopeSelect, focusFirstInvalid } from "./FormParts";
import {
  COMMAND_LABEL,
  FOLDER_PLACEHOLDER,
  OPINION_TEXT,
  REMOTE_LABEL,
  SOURCE_LABEL,
  SOURCE_PLACEHOLDER,
} from "./texts";
import { useSubmit } from "./useSubmit";

// 등록한 항목을 고치는 대화상자입니다. 그 종류가 고칠 수 있는 칸만 보입니다.
// (프로그램: 명령·읽는 곳, 도구: 구분·폴더·원격 이름, 그 밖: 구분) 종류와 이름은 고치지 않습니다. (지우고 다시 등록합니다)
// 장비도 고치지 않고 글로만 보입니다. (다른 장비로 옮기려면 지우고 다시 등록합니다)
// 프로그램의 업데이트 방식도 글로만 보이고 보내지 않습니다. (업데이트 방식은 터미널에서만 바꾸므로, 그 명령을 복사 단추와 함께 둡니다)
// 양식 값은 열릴 때의 값으로 한 번만 정합니다. (이 대화상자는 열릴 때마다 새로 그려집니다)
export function ItemEditDialog({
  item,
  knownSources,
  refresh,
  reportError,
  onSaving,
  onSaved,
  onClose,
}: {
  item: ItemView;
  // 이름으로 정해진 읽는 곳의 목록입니다. 프로그램 항목의 읽는 곳 칸 아래의 글을 고릅니다.
  knownSources: KnownSourceView[];
  refresh: () => Promise<void>;
  reportError: (e: unknown) => void;
  // 보내기를 시작하는 그때 부릅니다. 값 검사에 걸리거나 바뀐 것이 없어 보내지 않으면 부르지 않습니다.
  onSaving: () => void;
  // 저장한 답의 돌린 수(꺼진 올려도 됨의 수)를 넘깁니다.
  onSaved: (count: number | undefined) => void;
  onClose: () => void;
}) {
  const [values, setValues] = useState<ItemEditValues>(() => itemEditValuesOf(item));
  const [errors, setErrors] = useState<ItemEditErrors>({});
  const { busy, serverError, submit, clearError } = useSubmit(refresh, reportError);

  function set<K extends keyof ItemEditValues>(key: K, value: ItemEditValues[K]) {
    setValues((current) => ({ ...current, [key]: value }));
  }

  async function onSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    clearError();
    const found = itemEditErrors(item, values);
    setErrors(found);
    if (Object.keys(found).length > 0) {
      focusFirstInvalid(event.currentTarget, ["path"], found);
      return;
    }
    const request = itemEditRequest(item, values);
    // 바뀐 것이 없으면 보낼 것도 없습니다.
    if (Object.keys(request).length === 0) {
      onClose();
      return;
    }
    onSaving();
    await submit(
      () =>
        apiSend<ItemSaved>(
          "PUT",
          `/api/items${itemQuery(item.kind, item.name, item.device)}`,
          request,
        ),
      (saved) => {
        onSaved(saved.opinionsReverted);
        onClose();
      },
    );
  }

  return (
    <Dialog
      open
      onClose={() => {
        if (!busy) onClose();
      }}
      title="항목 수정"
      description={`${ITEM_KIND_LABEL[item.kind]} ${item.name}`}
      footer={
        <Button onClick={onClose} disabled={busy}>
          취소
        </Button>
      }
    >
      <form onSubmit={(event) => void onSubmit(event)} noValidate className="space-y-3">
        <div className="flex flex-col gap-1 text-[13px]">
          <span className="font-medium">장비</span>
          <span className="text-muted-foreground">{item.device ?? "—"}</span>
        </div>
        {item.kind === "program" ? (
          <>
            <Field label={COMMAND_LABEL}>
              <Input
                value={values.command}
                onChange={(e) => set("command", e.target.value)}
                name="command"
              />
            </Field>
            {/* 칸 아래의 글은 읽는 곳을 이미 적어 둔 항목에도 보입니다. 비우면 최신을 어디서 읽는지 말하는 글이기 때문입니다. */}
            <Field label={SOURCE_LABEL} hint={sourceHint(item.name, knownSources)}>
              <Input
                value={values.source}
                onChange={(e) => set("source", e.target.value)}
                placeholder={SOURCE_PLACEHOLDER}
                name="source"
              />
            </Field>
            {item.updateText && (
              <div className="flex flex-col gap-1 text-[13px]">
                <div className="font-medium">
                  업데이트 방식 <span>{opinionLabel(item)}</span>
                </div>
                <p className="text-[13px] text-muted-foreground">{OPINION_TEXT}</p>
                {item.opinionCommand && <CopyCommand text={item.opinionCommand} />}
              </div>
            )}
          </>
        ) : (
          <>
            {/* 회사 마켓플레이스의 것은 구분을 고를 수 없어 회사 글자만 보입니다. */}
            {item.scopeLocked ? (
              <div className="flex flex-col gap-1 text-[13px]">
                <span className="font-medium">구분</span>
                <span className="text-muted-foreground">회사</span>
              </div>
            ) : (
              <Field label="구분">
                <ScopeSelect
                  value={values.scope}
                  onChange={(e) => set("scope", e.target.value as Scope)}
                />
              </Field>
            )}
            {item.kind === "tool" && (
              <>
                <FolderField
                  label="폴더"
                  error={errors.path}
                  value={values.path}
                  onChange={(path) => set("path", path)}
                  placeholder={FOLDER_PLACEHOLDER}
                  reportError={reportError}
                />
                <Field label={REMOTE_LABEL}>
                  <Input
                    value={values.remote}
                    onChange={(e) => set("remote", e.target.value)}
                    name="remote"
                  />
                </Field>
              </>
            )}
          </>
        )}
        <FormFooter busy={busy} serverError={serverError} label="저장" />
      </form>
    </Dialog>
  );
}
