import {
  useEffect,
  useId,
  useRef,
  useState,
  type ComponentProps,
  type FormEvent,
  type Ref,
} from "react";
import { ApiError, apiSend, errorMessage } from "../../api";
import { CopyCommand } from "../../components/CopyCommand";
import { EmptyState } from "../../components/EmptyState";
import { Field } from "../../components/Field";
import { ScopeBadge } from "../../components/ScopeBadge";
import { Button } from "../../components/ui/button";
import { Input } from "../../components/ui/input";
import { Select } from "../../components/ui/select";
import { Spinner } from "../../components/ui/spinner";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "../../components/ui/table";
import { noAliasNote } from "../../lib/devices";
import {
  EMPTY_PROGRAM_FORM,
  EMPTY_TOOL_FORM,
  ITEM_KIND_LABEL,
  copyProgramRequest,
  opinionLabel,
  opinionsRevertedText,
  programErrors,
  programRequest,
  programsMissingOn,
  sourceHint,
  toolErrors,
  toolRequest,
  type ProgramFormErrors,
  type ProgramFormValues,
  type ToolFormErrors,
  type ToolFormValues,
} from "../../lib/items";
import type { DeviceView, ItemKind, ItemView, KnownSourceView, Scope } from "../../types";
import { FolderField } from "./FolderField";
import { FormFooter, ScopeSelect, focusFirstInvalid, formClass } from "./FormParts";
import { ItemEditDialog } from "./ItemEditDialog";
import {
  COMMAND_LABEL,
  FOLDER_PLACEHOLDER,
  REMOTE_LABEL,
  SOURCE_LABEL,
  SOURCE_PLACEHOLDER,
} from "./texts";
import { useSubmit } from "./useSubmit";

// 프로그램에는 구분이 없습니다. (그 항목이 있는 장비의 구분을 따릅니다)
const NO_SCOPE = "—";

// 제목 줄 아래의 글입니다. 다른 장비는 프로그램만 읽으므로 그 밖의 종류는 이 장비 것만 등록한다는 것을 알립니다.
const PROGRAMS_ONLY_NOTE =
  "도구, Claude 플러그인, 마켓플레이스, 스킬은 이 장비 것만 등록합니다. 다른 장비에는 프로그램만 등록할 수 있습니다.";
// 새 프로그램 양식의 칸 아래 글입니다.
// 장비가 하나도 없으면 고를 것이 없고, ssh 별칭이 없는 다른 장비는 등록해도 읽지 않습니다.
// 다른 장비를 고르면 명령에 적은 경로는 그 장비에서 찾습니다.
const NO_DEVICES_HINT = "먼저 장비를 등록하세요.";
const NO_ALIAS_HINT = "고른 장비는 ssh 별칭이 없어, 등록해도 읽지 않습니다.";
const OTHER_DEVICE_COMMAND_HINT = "경로를 적으면 그 장비에 있는 경로입니다.";

// 모두 등록 단추 곁의 글입니다. 이름은 길어지지 않게 앞의 둘만 보이고, 더 있으면 …로 줄입니다.
function missingNote(device: string, missing: readonly ItemView[]): string {
  const names = missing.slice(0, 2).map((item) => item.name);
  const more = missing.length > 2 ? ", …" : "";
  return `이 장비에 등록한 프로그램 가운데 ${device}에 아직 등록하지 않은 것이 ${missing.length}개 있습니다: ${names.join(", ")}${more}`;
}

// 모두 등록이 끝난 뒤의 글입니다. 등록만 하고 그 장비에서 읽지는 않았으므로 읽는 길을 알립니다.
// 글이 둘인 까닭은 ssh 별칭이 없는 장비는 점검해도 읽지 않기 때문입니다. 그런 장비에는 읽는다고 하지 않고, 별칭을 적어 읽게 하는 길을 알립니다.
function copiedText(count: number, device: string, hasAlias: boolean): string {
  return hasAlias
    ? `${count}개를 등록했습니다. 위의 "지금 점검"을 누르면 그 장비에서 읽습니다. 그 장비에 없는 프로그램은 "없음"으로 보입니다.`
    : `${count}개를 등록했습니다. ${noAliasNote(device)}`;
}

// 모두 등록이 거절되어 멈춘 뒤의 글입니다. count는 멈추기 전에 등록한 수, name은 거절된 프로그램, message는 서버의 글입니다.
function stoppedText(count: number, name: string, message: string): string {
  return `${count}개를 등록하고 멈췄습니다. ${name}: ${message}`;
}

// 항목 하나를 가리키는 값입니다. 이름은 장비와 종류마다 따로라 셋을 함께 씁니다.
type ItemRef = { device: string | null; kind: ItemKind; name: string };

// 줄의 단추 이름에 쓰는 글입니다. 이름이 같은 다른 종류의 항목과 가려지게 종류를 앞에 붙입니다.
// 장비가 정해진 항목은 같은 이름이 다른 장비에 있을 수 있어 장비를 맨 앞에 붙입니다.
const itemLabel = (item: ItemRef) => {
  const label = `${ITEM_KIND_LABEL[item.kind]} ${item.name}`;
  return item.device === null ? label : `${item.device} ${label}`;
};

// 등록한 장비 항목의 표와 "새 도구"·"새 프로그램" 양식입니다. 수정은 대화상자로, 삭제는 쪽의 확인 대화상자로 갑니다.
export function ItemsSection({
  items,
  devices,
  knownSources,
  refresh,
  reportError,
  onDelete,
  headingRef,
}: {
  items: ItemView[];
  // 등록한 장비입니다. 새 프로그램 양식의 장비 칸과, 표에서 이 장비의 줄을 앞에 두는 데 씁니다.
  devices: DeviceView[];
  // 이름으로 정해진 읽는 곳의 목록입니다. 새 프로그램 양식과 수정 대화상자의 읽는 곳 칸 아래 글에 씁니다.
  knownSources: KnownSourceView[];
  // 설정을 다시 불러오고, 그에 기대는 추천도 다시 불러옵니다.
  refresh: () => Promise<void>;
  reportError: (e: unknown) => void;
  // 지우기를 요청합니다. onSending은 지우는 요청을 보내기 직전에 부르는 함수로, 돌아간 의견의 안내 줄을 지웁니다.
  onDelete: (item: ItemRef, onSending: () => void) => void;
  // 지운 뒤 초점을 받을 제목입니다.
  headingRef: Ref<HTMLHeadingElement>;
}) {
  const headingId = useId();
  const thisDevice = devices.find((d) => d.isThis)?.name ?? null;
  // 열려 있는 새 양식입니다. 한 번에 하나만 엽니다.
  const [adding, setAdding] = useState<"tool" | "program" | null>(null);
  // 수정 중인 항목입니다. 대화상자는 설정이 새로 오면 그 항목의 새 값으로 다시 그립니다.
  const [editingRef, setEditingRef] = useState<ItemRef | null>(null);
  // 항목을 고친 답에서 의견이 알리기만으로 돌아간 수의 글입니다. 이 구역의 다음 저장이 시작되면 지웁니다.
  const [reverted, setReverted] = useState<string | null>(null);
  const clearReverted = () => setReverted(null);
  const editing = editingRef
    ? (items.find(
        (i) =>
          i.device === editingRef.device &&
          i.kind === editingRef.kind &&
          i.name === editingRef.name,
      ) ?? null)
    : null;

  function toggle(form: "tool" | "program") {
    setAdding((open) => (open === form ? null : form));
  }

  return (
    <section aria-labelledby={headingId} className="space-y-3">
      <div className="flex flex-wrap items-center gap-2">
        <h2
          id={headingId}
          ref={headingRef}
          tabIndex={-1}
          className="text-sm font-semibold outline-none"
        >
          등록한 항목
        </h2>
        <span className="text-xs text-muted-foreground">({items.length})</span>
        <Button
          size="sm"
          className="ml-auto"
          aria-expanded={adding === "tool"}
          onClick={() => toggle("tool")}
        >
          새 도구
        </Button>
        <Button size="sm" aria-expanded={adding === "program"} onClick={() => toggle("program")}>
          새 프로그램
        </Button>
      </div>
      {/* 자리는 늘 있어, 글이 생기면 화면 읽기 프로그램이 읽어 줍니다. */}
      <p role="status" className="text-[13px] font-medium">
        {reverted ?? ""}
      </p>
      <p className="text-[13px] text-muted-foreground">{PROGRAMS_ONLY_NOTE}</p>
      {adding === "tool" && (
        <NewToolForm
          refresh={refresh}
          reportError={reportError}
          onSaving={clearReverted}
          onDone={() => setAdding(null)}
        />
      )}
      {adding === "program" && (
        <NewProgramForm
          items={items}
          devices={devices}
          knownSources={knownSources}
          refresh={refresh}
          reportError={reportError}
          onSaving={clearReverted}
          onDone={() => setAdding(null)}
        />
      )}
      {items.length === 0 ? (
        <EmptyState>등록한 항목이 없습니다</EmptyState>
      ) : (
        <ItemTable
          items={items}
          thisDevice={thisDevice}
          onEdit={setEditingRef}
          onDelete={(item) => onDelete(item, clearReverted)}
        />
      )}
      {editing && (
        <ItemEditDialog
          item={editing}
          knownSources={knownSources}
          refresh={refresh}
          reportError={reportError}
          onSaving={clearReverted}
          onSaved={(count) => setReverted(opinionsRevertedText(count))}
          onClose={() => setEditingRef(null)}
        />
      )}
    </section>
  );
}

// 표의 차례입니다. 이 장비의 줄을 설정 순서로 먼저, 나머지(다른 장비와 장비가 정해지지 않은 것)를 설정 순서로 둡니다.
// 이 장비가 없으면 설정 순서 그대로입니다. 장비가 정해지지 않은 항목도 device가 null이라, null끼리 같다고 보면 그 항목들이 앞으로 모입니다.
function thisDeviceFirst(items: readonly ItemView[], thisDevice: string | null): ItemView[] {
  if (thisDevice === null) return [...items];
  return [
    ...items.filter((i) => i.device === thisDevice),
    ...items.filter((i) => i.device !== thisDevice),
  ];
}

function ItemTable({
  items,
  thisDevice,
  onEdit,
  onDelete,
}: {
  items: ItemView[];
  // 이 장비의 이름입니다. 없으면 null입니다.
  thisDevice: string | null;
  onEdit: (item: ItemRef) => void;
  onDelete: (item: ItemRef) => void;
}) {
  return (
    <Table>
      <TableHeader>
        <TableRow>
          <TableHead>장비</TableHead>
          <TableHead>종류</TableHead>
          <TableHead>이름</TableHead>
          <TableHead>구분</TableHead>
          <TableHead>
            <span className="sr-only">자세히</span>
          </TableHead>
          <TableHead>수정</TableHead>
          <TableHead>삭제</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {thisDeviceFirst(items, thisDevice).map((item) => {
          const ref = { device: item.device, kind: item.kind, name: item.name };
          return (
            <TableRow key={`${item.device ?? "—"}/${item.kind}/${item.name}`}>
              <TableCell>{item.device ?? "—"}</TableCell>
              <TableCell>{ITEM_KIND_LABEL[item.kind]}</TableCell>
              <TableCell className="font-medium">{item.name}</TableCell>
              <TableCell>
                {item.kind === "program" ? (
                  NO_SCOPE
                ) : (
                  <ScopeBadge scope={item.scope ?? "company"} />
                )}
              </TableCell>
              <TableCell className="whitespace-normal">
                <ItemDetails item={item} />
              </TableCell>
              <TableCell>
                <Button size="sm" aria-label={`${itemLabel(ref)} 수정`} onClick={() => onEdit(ref)}>
                  수정
                </Button>
              </TableCell>
              <TableCell>
                <Button
                  size="sm"
                  variant="danger"
                  aria-label={`${itemLabel(ref)} 삭제`}
                  onClick={() => onDelete(ref)}
                >
                  삭제
                </Button>
              </TableCell>
            </TableRow>
          );
        })}
      </TableBody>
    </Table>
  );
}

// 곁들임 칸: 도구는 폴더와 (적었으면) 견주는 원격 이름과 (있으면) 딸린 스킬 수, 프로그램은 (적었으면) 명령과 최신을 읽는 곳, (있으면) 의견과 바꾸는 명령입니다.
// 원격 이름을 적지 않은 도구는 origin과 견주므로 원격 이름을 보이지 않습니다.
function ItemDetails({ item }: { item: ItemView }) {
  if (item.kind === "tool") {
    return (
      <>
        {item.path && <div className="break-all">{item.path}</div>}
        {item.remote && (
          <div className="mt-0.5 text-xs break-all text-muted-foreground">원격 {item.remote}</div>
        )}
        {item.skills > 0 && (
          <div className="mt-0.5 text-xs text-muted-foreground">스킬 {item.skills}개</div>
        )}
      </>
    );
  }
  if (item.kind === "program") {
    return (
      <>
        {item.command && <code className="font-mono">{item.command}</code>}
        {item.source && (
          <div className="mt-0.5 text-xs break-all text-muted-foreground">{item.source}</div>
        )}
        {item.update && (
          <>
            <div className="mt-0.5 text-xs">
              의견 <span>{opinionLabel(item.update)}</span>
            </div>
            {item.opinionCommand && (
              <div className="mt-1">
                <CopyCommand text={item.opinionCommand} />
              </div>
            )}
          </>
        )}
      </>
    );
  }
  return null;
}

function NewToolForm({
  refresh,
  reportError,
  onSaving,
  onDone,
}: {
  refresh: () => Promise<void>;
  reportError: (e: unknown) => void;
  // 보내기를 시작하는 그때 부릅니다. 값 검사에 걸려 보내지 않으면 부르지 않습니다.
  onSaving: () => void;
  onDone: () => void;
}) {
  const [values, setValues] = useState<ToolFormValues>(EMPTY_TOOL_FORM);
  const [errors, setErrors] = useState<ToolFormErrors>({});
  const { busy, serverError, submit, clearError } = useSubmit(refresh, reportError);

  function set<K extends keyof ToolFormValues>(key: K, value: ToolFormValues[K]) {
    setValues((current) => ({ ...current, [key]: value }));
  }

  async function onSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    clearError();
    const found = toolErrors(values);
    setErrors(found);
    if (Object.keys(found).length > 0) {
      focusFirstInvalid(event.currentTarget, ["path"], found);
      return;
    }
    // 등록이 끝나면 양식을 닫습니다. 거절되면 값을 그대로 두고 까닭을 양식 아래에 보입니다.
    onSaving();
    await submit(() => apiSend("POST", "/api/items", toolRequest(values)), onDone);
  }

  return (
    <form onSubmit={(event) => void onSubmit(event)} noValidate className={formClass}>
      <div className="grid gap-3 sm:grid-cols-2">
        <FolderField
          label="폴더"
          error={errors.path}
          value={values.path}
          onChange={(path) => set("path", path)}
          placeholder={FOLDER_PLACEHOLDER}
          reportError={reportError}
        />
        <Field label="이름 (없으면 폴더 이름)">
          <Input value={values.name} onChange={(e) => set("name", e.target.value)} name="name" />
        </Field>
        <Field label="구분">
          <ScopeSelect
            value={values.scope}
            onChange={(e) => set("scope", e.target.value as Scope)}
          />
        </Field>
        <Field label={REMOTE_LABEL}>
          <Input
            value={values.remote}
            onChange={(e) => set("remote", e.target.value)}
            name="remote"
          />
        </Field>
      </div>
      <FormFooter busy={busy} serverError={serverError} label="도구 등록" />
    </form>
  );
}

// 새 프로그램의 장비를 고르는 칸입니다. 쓰는 곳이 새 프로그램 양식 하나라 이 파일에 둡니다.
// 등록한 장비를 설정 순서로 모두 보입니다. (서버도) 값은 장비 이름입니다.
// 이 장비가 없으면 처음에 고른 장비가 없으므로, 그때만 맨 앞에 빈 값("장비를 고르세요")을 둡니다.
function DeviceSelect({
  devices,
  ...props
}: Omit<ComponentProps<"select">, "children"> & { devices: readonly DeviceView[] }) {
  return (
    <Select {...props}>
      {!devices.some((d) => d.isThis) && <option value="">장비를 고르세요</option>}
      {devices.map(({ name, isThis, ssh }) => (
        <option key={name} value={name}>
          {isThis ? `${name} (이 장비)` : ssh === null ? `${name} (ssh 별칭 없음)` : name}
        </option>
      ))}
    </Select>
  );
}

// 다른 장비를 고르면, 이 장비에만 있는 프로그램을 그 장비에 한 번에 등록하는 단추도 보입니다. (장비들에 깔린 것이 거의 같아 하나씩 등록하는 일을 줄입니다)
function NewProgramForm({
  items,
  devices,
  knownSources,
  refresh,
  reportError,
  onSaving,
  onDone,
}: {
  // 등록한 항목 전부입니다. 이 장비에만 있는 프로그램을 셉니다.
  items: ItemView[];
  // 등록한 장비 전부입니다.
  devices: DeviceView[];
  // 이름으로 정해진 읽는 곳의 목록입니다. 읽는 곳 칸 아래의 글을 고릅니다.
  knownSources: KnownSourceView[];
  refresh: () => Promise<void>;
  reportError: (e: unknown) => void;
  // 보내기를 시작하는 그때 부릅니다(모두 등록도). 값 검사에 걸려 보내지 않으면 부르지 않습니다.
  onSaving: () => void;
  onDone: () => void;
}) {
  const thisDevice = devices.find((d) => d.isThis) ?? null;
  // 장비 칸의 처음 값은 이 장비이고, 이 장비가 없으면 "장비를 고르세요"(빈 글)입니다.
  const [values, setValues] = useState<ProgramFormValues>({
    ...EMPTY_PROGRAM_FORM,
    device: thisDevice?.name ?? "",
  });
  const [errors, setErrors] = useState<ProgramFormErrors>({});
  const { busy, serverError, submit, clearError } = useSubmit(refresh, reportError);
  // 모두 등록을 보내는 중인지와, 끝난 뒤에 보일 글입니다. stopped는 거절되어 멈췄는지입니다.
  const [copying, setCopying] = useState(false);
  const [copyResult, setCopyResult] = useState<{ text: string; stopped: boolean } | null>(null);
  const resultRef = useRef<HTMLParagraphElement>(null);
  // deps [copyResult]: 결과 글이 새로 생길 때마다 돕니다. 어느 칸의 일도 아니어서 글에 초점을 옮겨 화면 읽기 프로그램이 바로 읽게 합니다.
  useEffect(() => {
    if (copyResult) resultRef.current?.focus();
  }, [copyResult]);
  // 고른 장비입니다. 양식이 열린 동안 장비 목록이 바뀌어 고른 값이 목록에 없으면(장비가 없을 때 열고 이 장비를 등록함, 고른 장비의 이름을 바꾸거나 지움) 처음 값처럼 이 장비로 돌아갑니다.
  // (값을 그대로 믿으면 칸에는 브라우저가 고른 첫 선택지가 보이는데 등록 단추는 꺼진 채이고, 이미 보이는 선택지는 다시 골라도 change가 오지 않습니다. 고를 장비가 하나뿐이면 빠져나올 길이 없습니다)
  // 이 장비도 없으면 null이고, 그동안은 등록 단추를 끕니다.
  const chosen = devices.find((d) => d.name === values.device) ?? thisDevice;
  // 이 장비가 아닌 장비를 골랐는지입니다. 그 장비는 ssh로 읽으므로 칸 아래에 알릴 것이 있습니다.
  const other = chosen !== null && !chosen.isThis;
  const deviceHint =
    devices.length === 0
      ? NO_DEVICES_HINT
      : other && chosen.ssh === null
        ? NO_ALIAS_HINT
        : undefined;
  // 모두 등록할 장비와, 이 장비의 프로그램 가운데 그 장비에 아직 없는 것입니다. 다른 장비를 골랐을 때만 셉니다.
  // 이 장비가 없으면 베낄 프로그램이 없어 target이 null이고 missing은 비어 있습니다.
  const target = thisDevice !== null && other ? chosen : null;
  const missing =
    thisDevice !== null && target !== null
      ? programsMissingOn(items, thisDevice.name, target.name)
      : [];

  function set<K extends keyof ProgramFormValues>(key: K, value: ProgramFormValues[K]) {
    setValues((current) => ({ ...current, [key]: value }));
  }

  // list의 프로그램을 셀 때의 차례(설정 순서)로 하나씩 device에 등록합니다. 처음 거절된 곳에서 멈추고 나머지는 보내지 않습니다.
  // (남은 것은 다시 읽은 설정으로 다시 세어 단추에 남으므로, 까닭을 보고 고친 뒤 다시 누르면 이어서 등록합니다)
  async function copyAll(device: DeviceView, list: readonly ItemView[]) {
    setCopying(true);
    setCopyResult(null);
    clearError();
    onSaving();
    let copied = 0;
    let failed: { name: string; error: unknown } | null = null;
    for (const item of list) {
      try {
        await apiSend("POST", "/api/items", copyProgramRequest(item, device.name));
        copied += 1;
      } catch (e) {
        failed = { name: item.name, error: e };
        break;
      }
    }
    // 다시 읽기가 위쪽 오류 띠와 토큰 화면을 지우므로, 다시 읽은 다음에 알립니다. (쪽의 지우기와 같은 차례)
    await refresh();
    setCopying(false);
    if (failed === null) {
      setCopyResult({ text: copiedText(copied, device.name, device.ssh !== null), stopped: false });
    } else if (failed.error instanceof ApiError && failed.error.status === 401) {
      // 401(토큰 문제)은 양식의 일이 아니라 화면 전체의 일이라 위쪽으로 넘깁니다. (useSubmit과 같습니다)
      reportError(failed.error);
    } else {
      setCopyResult({
        text: stoppedText(copied, failed.name, errorMessage(failed.error)),
        stopped: true,
      });
    }
  }

  async function onSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    // 꺼진 등록 단추는 글 칸의 Enter 제출도 막습니다. 그래도 고른 장비가 없을 때와 모두 등록을 보내는 동안에는 어떻게 불리든 보내지 않도록 여기서도 막습니다.
    if (chosen === null || copying) return;
    clearError();
    const found = programErrors(values);
    setErrors(found);
    if (Object.keys(found).length > 0) {
      focusFirstInvalid(event.currentTarget, ["name"], found);
      return;
    }
    const request = programRequest({ ...values, device: chosen.name }, thisDevice?.name ?? null);
    onSaving();
    await submit(() => apiSend("POST", "/api/items", request), onDone);
  }

  return (
    <form onSubmit={(event) => void onSubmit(event)} noValidate className={formClass}>
      <div className="grid gap-3 sm:grid-cols-2">
        <Field label="장비" hint={deviceHint}>
          <DeviceSelect
            devices={devices}
            value={chosen?.name ?? ""}
            onChange={(e) => {
              set("device", e.target.value);
              // 결과 글은 고른 장비에 한 일이라 장비를 바꾸면 지웁니다.
              setCopyResult(null);
            }}
            disabled={devices.length === 0 || copying}
            name="device"
          />
        </Field>
        <Field label="이름" error={errors.name}>
          <Input
            value={values.name}
            onChange={(e) => set("name", e.target.value)}
            placeholder="demo-tool"
            name="name"
          />
        </Field>
        <Field label={COMMAND_LABEL} hint={other ? OTHER_DEVICE_COMMAND_HINT : undefined}>
          <Input
            value={values.command}
            onChange={(e) => set("command", e.target.value)}
            name="command"
          />
        </Field>
        {/* 칸 아래의 글은 지금 적힌 이름을 따라 바뀝니다. 비우면 최신을 어디서 읽는지 말합니다. */}
        <Field label={SOURCE_LABEL} hint={sourceHint(values.name, knownSources)}>
          <Input
            value={values.source}
            onChange={(e) => set("source", e.target.value)}
            placeholder={SOURCE_PLACEHOLDER}
            name="source"
          />
        </Field>
      </div>
      {target !== null && missing.length > 0 && (
        <div className="flex flex-wrap items-center gap-2">
          <p className="text-[13px] text-muted-foreground">{missingNote(target.name, missing)}</p>
          {/* 보내는 동안 disabled가 아니라 aria-disabled로 막습니다. disabled로 막으면 브라우저가 누른 단추에서 초점을 거둡니다. 다시 누르는 것은 onClick에서 막습니다. */}
          <Button
            size="sm"
            aria-disabled={copying || busy}
            className="aria-disabled:cursor-not-allowed aria-disabled:opacity-55"
            onClick={() => {
              if (!copying && !busy) void copyAll(target, missing);
            }}
          >
            {copying && <Spinner />}
            {`${missing.length}개 모두 등록`}
          </Button>
        </div>
      )}
      {copyResult && (
        <p
          ref={resultRef}
          tabIndex={-1}
          role={copyResult.stopped ? "alert" : "status"}
          className={
            copyResult.stopped
              ? "text-[13px] break-words text-sev-urgent outline-none"
              : "text-[13px] text-muted-foreground outline-none"
          }
        >
          {copyResult.text}
        </p>
      )}
      <FormFooter
        busy={busy}
        serverError={serverError}
        label="프로그램 등록"
        disabled={chosen === null || copying}
      />
    </form>
  );
}
