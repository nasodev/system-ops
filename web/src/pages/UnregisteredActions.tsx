// [Q1] 등록하지 않은 것의 등록 칸입니다. 어느 것을 그릴지는 unregisteredAction이 정합니다.
import { useState, type FormEvent } from "react";
import { apiSend } from "../api";
import { Field } from "../components/Field";
import { Button } from "../components/ui/button";
import { Dialog } from "../components/ui/dialog";
import { Input } from "../components/ui/input";
import { Spinner } from "../components/ui/spinner";
import {
  deployedRequest,
  firstName,
  otherRepository,
  projectPath,
  registerRequest,
  SETTINGS_REASON_TEXT,
  unregisteredAction,
} from "../lib/deployActions";
import { deployedLabel } from "../lib/devices";
import { NAME_REQUIRED } from "../lib/settings";
import { WAIT_CHECK_TITLE } from "../lib/update";
import type { ProjectView, UnregisteredDeploy } from "../types";
import { RegisterLink } from "./programParts";
import { ERROR_CLASS } from "./lineClasses";
import { FolderField } from "./settings/FolderField";
import { FormFooter, focusFirstInvalid } from "./settings/FormParts";
import { useSubmit } from "./settings/useSubmit";

// 단추가 없는 줄의 글입니다. 등록 화면의 프로젝트 표에서 떠 있는 곳이 없을 때와 같은 글입니다.
const NO_DEPLOYED = "—";

const MARK_LABEL = "떠 있는 곳으로 적기";
// 점검이 도는 동안 꺼진 단추의 title입니다. 등록 단추도 씁니다. 글은 올리기 단추와 같은 하나입니다.
const CHECKING_TITLE = WAIT_CHECK_TITLE;
const CONFIRM_TITLE = "떠 있는 곳 바꾸기";
const CONFIRM_LABEL = "바꾸기";

const REGISTER_LABEL = "등록";
const REGISTER_TITLE = "프로젝트 등록";
const REMOTE_LABEL = "등록할 원격 주소";
const REMOTE_NOTE = "서버에서 읽은 값으로 채웠습니다";
const FOLDER_LABEL = "폴더 (선택)";
// [Q2] 서버 폴더를 견주는 길이 정해지면 이 글도 바뀔 수 있습니다.
const FOLDER_NOTE =
  "system-ops를 켠 장비에 받아 둔 폴더가 있으면 적으세요. 폴더가 있어야 반영된 커밋을 기준 가지와 견줍니다. 비우면 폴더 없이 등록합니다.";
const OTHER_VALUES_NOTE = "개인 계정 목록과 그 밖의 값은 등록 화면에서 고칩니다.";

// 같은 저장소로 등록한 프로젝트가 둘 이상일 때의 글입니다. 단추가 어느 하나를 고르지 않습니다.
function manyText(names: readonly string[]): string {
  return `같은 저장소로 등록한 프로젝트가 여럿입니다: ${names.join(", ")}. 등록 화면의 프로젝트 수정에서 떠 있는 곳을 적으세요.`;
}

// 떠 있는 곳으로 적기 단추의 aria-label입니다. 어느 프로젝트를 어느 서버로 적는지 읽힙니다.
function markAriaLabel(project: string, server: string): string {
  return `${project}의 떠 있는 곳을 ${server}으로 적기`;
}

// 이미 떠 있는 곳이 적힌 프로젝트를 바꾸기 전에 묻는 글입니다.
function confirmText(project: string, label: string, server: string): string {
  return `${project}의 떠 있는 곳이 지금 "${label}"입니다. ${server}으로 바꿉니다.`;
}

// 등록 창의 첫 줄입니다. 이름은 후보의 이름입니다.
function registerIntro(server: string, name: string): string {
  return `${server}에 떠 있는 ${name}을 개인 프로젝트로 등록합니다.`;
}

export function UnregisteredActions({
  row,
  projects,
  server,
  checking,
  refresh,
  reportError,
  onOtherRepository,
}: {
  // 등록하지 않은 것 한 줄입니다.
  row: UnregisteredDeploy;
  // 설정의 프로젝트입니다. 같은 저장소로 등록한 이름을 셉니다.
  projects: readonly ProjectView[];
  // 이 서버의 이름입니다. 단추의 글과 보내는 본문에 씁니다.
  server: string;
  // 점검이 도는 동안 참입니다. 그동안 단추를 끕니다.
  checking: boolean;
  // 보낸 뒤 보고서와 설정을 다시 읽습니다.
  refresh: () => Promise<void>;
  // 401을 위쪽으로 넘깁니다.
  reportError: (e: unknown) => void;
  // 폴더로 등록한 답이 다른 저장소면 부릅니다. 둘째 묶음이 표 위에 알리는 줄을 적습니다.
  onOtherRepository: (candidate: string) => void;
}) {
  const action = unregisteredAction(row, projects);
  switch (action.kind) {
    case "none":
      return <>{NO_DEPLOYED}</>;
    case "mark":
      return (
        <MarkDeployed
          project={action.project}
          server={server}
          checking={checking}
          refresh={refresh}
          reportError={reportError}
        />
      );
    case "many":
      return (
        <>
          <p className="whitespace-normal break-keep text-muted-foreground">
            {manyText(action.names)}
          </p>
          <RegisterLink guideFor={server} />
        </>
      );
    case "settings":
      return (
        <>
          <p className="whitespace-normal break-keep text-muted-foreground">
            {SETTINGS_REASON_TEXT[action.reason]}
          </p>
          <RegisterLink guideFor={server} />
        </>
      );
    case "register":
      return (
        <RegisterButton
          row={row}
          remote={action.remote}
          server={server}
          checking={checking}
          refresh={refresh}
          reportError={reportError}
          onOtherRepository={onOtherRepository}
        />
      );
  }
}

// 같은 저장소로 등록한 프로젝트 하나의 떠 있는 곳을 이 서버로 적는 단추입니다.
// 떠 있는 곳이 비어 있으면 바로 보내고, 적혀 있으면 확인 창에서 바꾸기를 누른 뒤에 보냅니다.
// 실패하면 서버의 글을 단추 아래에 적고, 401만 위쪽으로 넘깁니다(useSubmit).
function MarkDeployed({
  project,
  server,
  checking,
  refresh,
  reportError,
}: {
  // 떠 있는 곳을 고칠 설정의 프로젝트입니다.
  project: ProjectView;
  // 이 서버의 이름입니다. 보내는 본문의 떠 있는 곳입니다.
  server: string;
  // 점검이 도는 동안 참입니다. 그동안 단추를 끕니다.
  checking: boolean;
  // 보낸 뒤 보고서와 설정을 다시 읽습니다.
  refresh: () => Promise<void>;
  // 401을 위쪽으로 넘깁니다.
  reportError: (e: unknown) => void;
}) {
  const { busy, serverError, submit } = useSubmit(refresh, reportError);
  const [confirming, setConfirming] = useState(false);
  // 확인 창의 이름표입니다. 떠 있는 곳이 적혀 있을 때만 값이 있고, 그때만 창을 엽니다.
  const label = deployedLabel(project.deployed);

  function send() {
    void submit(
      () => apiSend("PUT", projectPath(project.name), deployedRequest(server)),
      () => {},
    );
  }

  return (
    <div>
      {/* 보내는 동안은 disabled가 아니라 aria-disabled로 막습니다. disabled로 막으면 브라우저가 누른 단추에서
          초점을 거둬(body로 떨어집니다) 거절된 뒤 키보드로 쓰는 사람이 화면 맨 위로 돌아갑니다. 다시 누르는 것은 onClick에서 막습니다.
          점검이 도는 동안은 누르기 전부터 꺼 두는 것이라 disabled 그대로입니다. */}
      <Button
        size="sm"
        aria-label={markAriaLabel(project.name, server)}
        disabled={checking}
        aria-disabled={busy}
        className="aria-disabled:cursor-not-allowed aria-disabled:opacity-55"
        title={checking ? CHECKING_TITLE : undefined}
        onClick={() => {
          if (busy) return;
          if (project.deployed === undefined) send();
          else setConfirming(true);
        }}
      >
        {busy && <Spinner />}
        {MARK_LABEL}
      </Button>
      {serverError && (
        <p role="alert" className={ERROR_CLASS}>
          {serverError}
        </p>
      )}
      {label !== null && (
        <Dialog
          open={confirming}
          onClose={() => setConfirming(false)}
          title={CONFIRM_TITLE}
          description={confirmText(project.name, label, server)}
          footer={
            <>
              <Button onClick={() => setConfirming(false)}>취소</Button>
              <Button
                variant="primary"
                onClick={() => {
                  setConfirming(false);
                  send();
                }}
              >
                {CONFIRM_LABEL}
              </Button>
            </>
          }
        />
      )}
    </div>
  );
}

// 같은 저장소로 등록한 프로젝트가 없는 후보를 개인 프로젝트로 등록하는 창을 여는 단추입니다.
// 점검이 도는 동안에는 이 단추만 끄고, 창 안의 단추는 끄지 않습니다(등록은 점검 잠금을 잡지 않습니다).
function RegisterButton({
  row,
  remote,
  server,
  checking,
  refresh,
  reportError,
  onOtherRepository,
}: {
  // 등록할 후보 한 줄입니다.
  row: UnregisteredDeploy;
  // candidateRemote가 만든 주소입니다.
  remote: string;
  // 이 서버의 이름입니다. 등록하는 프로젝트의 떠 있는 곳입니다.
  server: string;
  // 점검이 도는 동안 참입니다. 그동안 단추를 끕니다.
  checking: boolean;
  // 등록한 뒤 보고서와 설정을 다시 읽습니다.
  refresh: () => Promise<void>;
  // 401을 위쪽으로 넘깁니다.
  reportError: (e: unknown) => void;
  // 폴더로 등록한 답이 다른 저장소면 부릅니다.
  onOtherRepository: (candidate: string) => void;
}) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <Button
        size="sm"
        aria-label={`${row.name} ${REGISTER_LABEL}`}
        disabled={checking}
        title={checking ? CHECKING_TITLE : undefined}
        onClick={() => setOpen(true)}
      >
        {REGISTER_LABEL}
      </Button>
      {open && (
        <RegisterDialog
          row={row}
          remote={remote}
          server={server}
          refresh={refresh}
          reportError={reportError}
          onClose={() => setOpen(false)}
          onOtherRepository={onOtherRepository}
        />
      )}
    </>
  );
}

// 등록 창입니다. 원격 주소, 구분, 떠 있는 곳은 글로만 보이고 이름과 폴더만 적습니다.
// 성공하면 창을 닫고 다시 읽습니다. 거절되면 창을 닫지 않고 서버의 글을 그대로 적습니다(useSubmit, FormFooter).
// 폴더 고르기 단추는 켜지 않으므로(FolderPickerContext를 넣지 않음) 폴더는 손으로 적습니다.
function RegisterDialog({
  row,
  remote,
  server,
  refresh,
  reportError,
  onClose,
  onOtherRepository,
}: {
  // 등록할 후보 한 줄입니다.
  row: UnregisteredDeploy;
  // candidateRemote가 만든 주소입니다. 폴더 칸을 비우면 이 주소를 보냅니다.
  remote: string;
  // 이 서버의 이름입니다. 등록하는 프로젝트의 떠 있는 곳입니다.
  server: string;
  // 등록한 뒤 보고서와 설정을 다시 읽습니다.
  refresh: () => Promise<void>;
  // 401을 위쪽으로 넘깁니다.
  reportError: (e: unknown) => void;
  // 창을 닫습니다.
  onClose: () => void;
  // 폴더로 등록한 답이 다른 저장소면 부릅니다.
  onOtherRepository: (candidate: string) => void;
}) {
  // 이름의 처음 값은 저장소 글의 마지막 "/" 뒤입니다. register 갈래의 후보는 repo가 늘 있습니다.
  const [values, setValues] = useState(() => ({ name: firstName(row.repo ?? ""), path: "" }));
  const [errors, setErrors] = useState<{ name?: string }>({});
  const { busy, serverError, submit, clearError } = useSubmit(refresh, reportError);

  async function onSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    clearError();
    if (values.name.trim() === "") {
      const found = { name: NAME_REQUIRED };
      setErrors(found);
      focusFirstInvalid(event.currentTarget, ["name"], found);
      return;
    }
    setErrors({});
    const withFolder = values.path.trim() !== "";
    // useSubmit은 send의 답을 버리므로 답을 여기에 받아 둡니다.
    const box: { answer: ProjectView | null } = { answer: null };
    await submit(
      async () => {
        box.answer = await apiSend<ProjectView>(
          "POST",
          "/api/projects",
          registerRequest({ remote, name: values.name, path: values.path }, server),
        );
      },
      () => {
        onClose();
        if (withFolder && box.answer !== null && otherRepository(row, box.answer)) {
          onOtherRepository(row.name);
        }
      },
    );
  }

  return (
    <Dialog
      open
      onClose={() => {
        if (!busy) onClose();
      }}
      title={REGISTER_TITLE}
      description={registerIntro(server, row.name)}
      footer={
        <Button onClick={onClose} disabled={busy}>
          취소
        </Button>
      }
    >
      <form onSubmit={(event) => void onSubmit(event)} noValidate className="space-y-3">
        <div className="flex flex-col gap-1 text-[13px]">
          <span className="font-medium">{REMOTE_LABEL}</span>
          <span className="min-w-0 break-all text-muted-foreground">{remote}</span>
          <span className="text-xs text-muted-foreground">{REMOTE_NOTE}</span>
        </div>
        <div className="flex flex-col gap-1 text-[13px]">
          <span className="font-medium">구분</span>
          <span className="min-w-0 break-all text-muted-foreground">개인</span>
        </div>
        <div className="flex flex-col gap-1 text-[13px]">
          <span className="font-medium">떠 있는 곳</span>
          <span className="min-w-0 break-all text-muted-foreground">{server}</span>
        </div>
        <Field label="이름" error={errors.name}>
          <Input
            value={values.name}
            onChange={(e) => {
              const name = e.target.value;
              setValues((current) => ({ ...current, name }));
            }}
            name="name"
          />
        </Field>
        <FolderField
          label={FOLDER_LABEL}
          value={values.path}
          onChange={(path) => setValues((current) => ({ ...current, path }))}
          reportError={reportError}
        />
        <p className="text-xs text-muted-foreground">{FOLDER_NOTE}</p>
        <FormFooter busy={busy} serverError={serverError} label={REGISTER_TITLE} />
        <p className="text-xs text-muted-foreground">{OTHER_VALUES_NOTE}</p>
      </form>
    </Dialog>
  );
}
