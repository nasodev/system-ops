import { Fragment, useId, useState, type FormEvent, type Ref } from "react";
import { apiSend } from "../../api";
import { EmptyState } from "../../components/EmptyState";
import { Field } from "../../components/Field";
import { ScopeBadge } from "../../components/ScopeBadge";
import { Button } from "../../components/ui/button";
import { Input } from "../../components/ui/input";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "../../components/ui/table";
import { deployedLabel } from "../../lib/devices";
import {
  EMPTY_PROJECT_FORM,
  deployedAfterScope,
  projectErrors,
  projectRequest,
  type KindChoice,
  type ProjectFormErrors,
  type ProjectFormValues,
} from "../../lib/settings";
import type { DeviceView, ProjectView, Scope } from "../../types";
import { FolderField } from "./FolderField";
import {
  DeployedSelect,
  FormFooter,
  KindSelect,
  ScopeSelect,
  focusFirstInvalid,
  formClass,
} from "./FormParts";
import { ProjectEditDialog } from "./ProjectEditDialog";
import { BASE_PLACEHOLDER, DEPLOYED_HINT, NO_REMOTE } from "./texts";
import { useSubmit } from "./useSubmit";

const NO_FOLDER = "이 장비에 폴더 없음";
const NO_DEPLOYED = "—";
const DEFAULT_BASE = "기본 가지";

// 등록한 프로젝트의 표와 "새 프로젝트" 양식입니다. 수정은 대화상자로, 삭제는 쪽의 확인 대화상자로 갑니다.
export function ProjectsSection({
  projects,
  devices,
  refresh,
  reportError,
  onDelete,
  headingRef,
}: {
  projects: ProjectView[];
  // 떠 있는 곳으로 고를 서버를 찾는 데 씁니다.
  devices: DeviceView[];
  // 설정을 다시 불러오고, 그에 기대는 추천도 다시 불러옵니다.
  refresh: () => Promise<void>;
  reportError: (e: unknown) => void;
  // 지우기를 요청합니다. onSending은 지우는 요청을 보내기 직전에 부르는 함수로, 구분을 바꿔 지운 칸의 줄을 지웁니다.
  onDelete: (name: string, onSending: () => void) => void;
  // 지운 뒤 초점을 받을 제목입니다.
  headingRef: Ref<HTMLHeadingElement>;
}) {
  const headingId = useId();
  const [adding, setAdding] = useState(false);
  // 수정 중인 프로젝트의 이름입니다. 대화상자는 설정이 새로 오면 그 이름의 새 값으로 다시 그립니다.
  const [editingName, setEditingName] = useState<string | null>(null);
  const editing = projects.find((p) => p.name === editingName) ?? null;
  // 프로젝트를 고친 답에서 구분을 바꿔 지운 칸의 줄입니다(서버의 글 그대로). 이 구역의 다음 저장이 시작되면 지웁니다.
  const [cleared, setCleared] = useState<string | null>(null);
  const clearCleared = () => setCleared(null);

  return (
    <section aria-labelledby={headingId} className="space-y-3">
      <div className="flex flex-wrap items-center gap-2">
        <h2
          id={headingId}
          ref={headingRef}
          tabIndex={-1}
          className="text-sm font-semibold outline-none"
        >
          등록한 프로젝트
        </h2>
        <span className="text-xs text-muted-foreground">({projects.length})</span>
        <Button
          size="sm"
          className="ml-auto"
          aria-expanded={adding}
          onClick={() => setAdding((open) => !open)}
        >
          새 프로젝트
        </Button>
      </div>
      {/* 자리는 늘 있어, 글이 생기면 화면 읽기 프로그램이 읽어 줍니다. */}
      <p role="status" className="text-[13px] font-medium">
        {cleared ?? ""}
      </p>
      {adding && (
        <NewProjectForm
          devices={devices}
          refresh={refresh}
          reportError={reportError}
          onSaving={clearCleared}
          onDone={() => setAdding(false)}
        />
      )}
      {projects.length === 0 ? (
        <EmptyState>
          등록한 프로젝트가 없습니다. 아래 추천에서 고르거나 새 프로젝트를 더하세요
        </EmptyState>
      ) : (
        <ProjectTable
          projects={projects}
          onEdit={setEditingName}
          onDelete={(name) => onDelete(name, clearCleared)}
        />
      )}
      {editing && (
        <ProjectEditDialog
          project={editing}
          devices={devices}
          refresh={refresh}
          reportError={reportError}
          onSaving={clearCleared}
          onSaved={(line) => setCleared(line ?? null)}
          onClose={() => setEditingName(null)}
        />
      )}
    </section>
  );
}

function ProjectTable({
  projects,
  onEdit,
  onDelete,
}: {
  projects: ProjectView[];
  onEdit: (name: string) => void;
  onDelete: (name: string) => void;
}) {
  return (
    <Table>
      <TableHeader>
        <TableRow>
          <TableHead>이름</TableHead>
          <TableHead>구분</TableHead>
          <TableHead>원격</TableHead>
          <TableHead>폴더</TableHead>
          <TableHead>기준 가지</TableHead>
          <TableHead>떠 있는 곳</TableHead>
          <TableHead>수정</TableHead>
          <TableHead>삭제</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {projects.map((project) => (
          <Fragment key={project.name}>
            {/* 막힌 프로젝트는 아래 줄에 까닭이 붙으므로, 두 줄이 한 줄처럼 보이게 아래 경계를 뺍니다. */}
            <TableRow className={project.blocked ? "border-b-0" : undefined}>
              <TableCell className="font-medium">{project.name}</TableCell>
              <TableCell>
                <ScopeBadge scope={project.scope} />
              </TableCell>
              <TableCell>
                {project.remote ?? NO_REMOTE}
                {project.subdir && (
                  <div className="mt-0.5 text-xs text-muted-foreground">
                    하위 폴더: {project.subdir}
                  </div>
                )}
              </TableCell>
              <TableCell>{project.path ?? NO_FOLDER}</TableCell>
              <TableCell>{project.base ?? DEFAULT_BASE}</TableCell>
              <TableCell>{deployedLabel(project.deployed) ?? NO_DEPLOYED}</TableCell>
              <TableCell>
                <Button
                  size="sm"
                  aria-label={`${project.name} 수정`}
                  onClick={() => onEdit(project.name)}
                >
                  수정
                </Button>
              </TableCell>
              <TableCell>
                <Button
                  size="sm"
                  variant="danger"
                  aria-label={`${project.name} 삭제`}
                  onClick={() => onDelete(project.name)}
                >
                  삭제
                </Button>
              </TableCell>
            </TableRow>
            {project.blocked && (
              <TableRow>
                <TableCell colSpan={8} className="pt-0 text-xs whitespace-normal text-sev-urgent">
                  막힘: {project.blocked}
                </TableCell>
              </TableRow>
            )}
          </Fragment>
        ))}
      </TableBody>
    </Table>
  );
}

function NewProjectForm({
  devices,
  refresh,
  reportError,
  onSaving,
  onDone,
}: {
  devices: DeviceView[];
  refresh: () => Promise<void>;
  reportError: (e: unknown) => void;
  // 보내기 바로 앞에 부릅니다(화면 검사에서 멈춘 누름은 부르지 않습니다).
  onSaving: () => void;
  onDone: () => void;
}) {
  const [values, setValues] = useState<ProjectFormValues>(EMPTY_PROJECT_FORM);
  const [errors, setErrors] = useState<ProjectFormErrors>({});
  const { busy, serverError, submit, clearError } = useSubmit(refresh, reportError);

  function set<K extends keyof ProjectFormValues>(key: K, value: ProjectFormValues[K]) {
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
    const found = projectErrors(values);
    setErrors(found);
    if (Object.keys(found).length > 0) {
      focusFirstInvalid(event.currentTarget, ["path"], found);
      return;
    }
    onSaving();
    // 등록이 끝나면 양식을 닫습니다. 거절되면 값을 그대로 두고 까닭을 양식 아래에 보입니다.
    await submit(() => apiSend("POST", "/api/projects", projectRequest(values)), onDone);
  }

  return (
    <form onSubmit={(event) => void onSubmit(event)} noValidate className={formClass}>
      <div className="grid gap-3 sm:grid-cols-2">
        <FolderField
          label="폴더"
          error={errors.path}
          value={values.path}
          onChange={(path) => set("path", path)}
          placeholder="~/code/demo-blog"
          reportError={reportError}
        />
        <Field label="이름">
          <Input
            value={values.name}
            onChange={(e) => set("name", e.target.value)}
            placeholder="비우면 폴더 이름을 씁니다"
            name="name"
          />
        </Field>
        <Field label="구분">
          <ScopeSelect value={values.scope} onChange={(e) => setScope(e.target.value as Scope)} />
        </Field>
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
      </div>
      <FormFooter busy={busy} serverError={serverError} label="프로젝트 등록" />
    </form>
  );
}
