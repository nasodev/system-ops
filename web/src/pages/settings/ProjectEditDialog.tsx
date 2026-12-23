import { useState, type FormEvent } from "react";
import { apiSend } from "../../api";
import { Field } from "../../components/Field";
import { Button } from "../../components/ui/button";
import { Dialog } from "../../components/ui/dialog";
import { Input } from "../../components/ui/input";
import {
  deployedAfterScope,
  editErrors,
  editRequest,
  editValuesOf,
  type KindChoice,
  type ProjectEditErrors,
  type ProjectEditValues,
} from "../../lib/settings";
import type { DeviceView, ProjectSaved, ProjectView, Scope } from "../../types";
import { FolderField } from "./FolderField";
import {
  DeployedSelect,
  FormFooter,
  KindSelect,
  ScopeSelect,
  focusFirstInvalid,
} from "./FormParts";
import { BASE_PLACEHOLDER, DEPLOYED_HINT, NO_REMOTE } from "./texts";
import { useSubmit } from "./useSubmit";

// 등록한 프로젝트의 이름·구분·폴더·종류·기준 가지를 고치는 대화상자입니다.
// 원격 주소는 고칠 수 없고, 폴더에서 다시 읽게만 할 수 있습니다.
// project는 설정이 다시 불러와질 때마다 새 값으로 들어오므로, 다시 읽은 원격이 바로 보입니다.
// 양식 값은 열릴 때의 값으로 한 번만 정합니다. (이 대화상자는 열릴 때마다 새로 그려집니다)
export function ProjectEditDialog({
  project,
  devices,
  refresh,
  reportError,
  onSaving,
  onSaved,
  onClose,
}: {
  project: ProjectView;
  devices: DeviceView[];
  refresh: () => Promise<void>;
  reportError: (e: unknown) => void;
  // 저장(원격 다시 읽기도)을 보내기 바로 앞에 부릅니다. 보낼 것이 없는 저장은 부르지 않습니다.
  onSaving: () => void;
  // 저장의 답에 실린, 구분을 바꿔 지운 칸의 줄을 넘깁니다. 지운 것이 없으면 undefined입니다.
  onSaved: (line: string | undefined) => void;
  onClose: () => void;
}) {
  const [values, setValues] = useState<ProjectEditValues>(() => editValuesOf(project));
  const [errors, setErrors] = useState<ProjectEditErrors>({});
  const { busy, serverError, submit, clearError } = useSubmit(refresh, reportError);
  // 이름을 고쳐도 주소에는 열릴 때의 이름을 씁니다. (고친 이름은 이 요청이 끝나야 생깁니다)
  const url = `/api/projects/${encodeURIComponent(project.name)}`;

  function set<K extends keyof ProjectEditValues>(key: K, value: ProjectEditValues[K]) {
    setValues((current) => ({ ...current, [key]: value }));
  }

  // 구분을 바꿔 고른 서버가 선택지에서 빠지면 떠 있는 곳은 "없음"이 됩니다.
  function setScope(scope: Scope) {
    setValues((current) => ({
      ...current,
      scope,
      deployed: deployedAfterScope(current.deployed, devices, scope),
    }));
  }

  async function onSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    clearError();
    const found = editErrors(project, values);
    setErrors(found);
    if (Object.keys(found).length > 0) {
      focusFirstInvalid(event.currentTarget, ["name", "path"], found);
      return;
    }
    const request = editRequest(project, values);
    // 바뀐 것이 없으면 보낼 것도 없습니다.
    if (Object.keys(request).length === 0) {
      onClose();
      return;
    }
    onSaving();
    await submit(
      () => apiSend<ProjectSaved>("PUT", url, request),
      (saved) => {
        onSaved(saved.clearedLine);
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
      title="프로젝트 수정"
      description={project.name}
      footer={
        <Button onClick={onClose} disabled={busy}>
          취소
        </Button>
      }
    >
      <form onSubmit={(event) => void onSubmit(event)} noValidate className="space-y-3">
        <Field label="이름" error={errors.name}>
          <Input value={values.name} onChange={(e) => set("name", e.target.value)} name="name" />
        </Field>
        <Field label="구분">
          <ScopeSelect value={values.scope} onChange={(e) => setScope(e.target.value as Scope)} />
        </Field>
        <FolderField
          label="폴더"
          error={errors.path}
          value={values.path}
          onChange={(path) => set("path", path)}
          placeholder="~/code/demo-blog"
          reportError={reportError}
        />
        <Field label="종류">
          <KindSelect
            value={values.kind}
            onChange={(e) => set("kind", e.target.value as KindChoice)}
          />
        </Field>
        <Field label="기준 가지">
          <Input
            value={values.base}
            onChange={(e) => set("base", e.target.value)}
            placeholder={BASE_PLACEHOLDER}
            name="base"
          />
        </Field>
        <Field label="떠 있는 곳" hint={DEPLOYED_HINT}>
          <DeployedSelect
            devices={devices}
            scope={values.scope}
            value={values.deployed}
            onChange={(e) => set("deployed", e.target.value)}
          />
        </Field>
        <div className="flex flex-col gap-1 text-[13px]">
          <span className="font-medium">원격</span>
          <div className="flex min-w-0 flex-wrap items-center gap-2">
            <span className="min-w-0 break-all text-muted-foreground">
              {project.remote ?? NO_REMOTE}
            </span>
            <Button
              size="sm"
              disabled={busy || project.path === undefined}
              onClick={() => {
                onSaving();
                void submit(
                  () => apiSend<ProjectSaved>("PUT", url, { reread: true }),
                  (saved) => onSaved(saved.clearedLine),
                );
              }}
            >
              원격 다시 읽기
            </Button>
          </div>
        </div>
        <FormFooter busy={busy} serverError={serverError} label="저장" />
      </form>
    </Dialog>
  );
}
