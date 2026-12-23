import { useId, useState, type FormEvent, type Ref } from "react";
import { apiSend } from "../../api";
import { EmptyState } from "../../components/EmptyState";
import { ScopeBadge } from "../../components/ScopeBadge";
import { Button } from "../../components/ui/button";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "../../components/ui/table";
import { DEVICE_KIND_LABEL, REGISTER_THIS_NOTE } from "../../lib/devices";
import { opinionsRevertedText } from "../../lib/items";
import {
  EMPTY_DEVICE_FORM,
  deviceErrors,
  deviceRequest,
  type DeviceFormErrors,
  type DeviceFormValues,
} from "../../lib/settings";
import type { DeviceSaved, DeviceView } from "../../types";
import { DeviceEditDialog } from "./DeviceEditDialog";
import { DeviceFields, FormFooter, focusFirstInvalid, formClass } from "./FormParts";
import { useSubmit } from "./useSubmit";

const THIS_DEVICE_CANNOT_DELETE = "이 장비로 정한 장비는 지울 수 없습니다";
const DEPLOYED_CANNOT_DELETE = "프로젝트가 떠 있다고 적은 장비는 지울 수 없습니다";
const ITEMS_CANNOT_DELETE = "항목을 등록한 장비는 지울 수 없습니다";

// 지울 수 없는 까닭입니다. 지울 수 있으면 null입니다. (서버도 같은 까닭으로 거절합니다)
function deleteBlockedReason(device: DeviceView): string | null {
  if (device.isThis) return THIS_DEVICE_CANNOT_DELETE;
  if (device.projects.length > 0) return DEPLOYED_CANNOT_DELETE;
  if (device.items > 0) return ITEMS_CANNOT_DELETE;
  return null;
}

// 등록한 장비의 표와 "새 장비" 양식입니다. 수정은 대화상자로, 삭제는 쪽의 확인 대화상자로 갑니다.
// 이 장비가 등록돼 있지 않으면 안내를 보이고, "이 장비입니다"를 켠 양식을 열어 둡니다.
export function DevicesSection({
  devices,
  hasThisDevice,
  refresh,
  reportError,
  onDelete,
  headingRef,
}: {
  devices: DeviceView[];
  // 이 장비로 정한 장비가 설정에 있는지입니다.
  hasThisDevice: boolean;
  refresh: () => Promise<void>;
  reportError: (e: unknown) => void;
  // 지우기를 요청합니다. onSending은 지우는 요청을 보내기 직전에 부르는 함수로, 돌아간 의견의 안내 줄을 지웁니다.
  onDelete: (name: string, onSending: () => void) => void;
  // 지운 뒤 초점을 받을 제목입니다.
  headingRef: Ref<HTMLHeadingElement>;
}) {
  const headingId = useId();
  const [adding, setAdding] = useState(false);
  // 양식을 닫고 새로 열 때 값을 비우기 위한 번호입니다. (안내 때문에 열려 있는 양식은 닫히지 않으므로 이것으로 비웁니다)
  const [formKey, setFormKey] = useState(0);
  // 수정 중인 장비의 이름입니다. 대화상자는 설정이 새로 오면 그 이름의 새 값으로 다시 그립니다.
  const [editingName, setEditingName] = useState<string | null>(null);
  const editing = devices.find((d) => d.name === editingName) ?? null;
  // 장비를 더하거나 고친 답에서 의견이 알리기만으로 돌아간 수의 글입니다. 이 구역의 다음 저장이 시작되면 지웁니다.
  const [reverted, setReverted] = useState<string | null>(null);
  const clearReverted = () => setReverted(null);
  const showReverted = (count: number | undefined) => setReverted(opinionsRevertedText(count));
  const needsThis = !hasThisDevice;
  const formOpen = adding || needsThis;

  return (
    <section aria-labelledby={headingId} className="space-y-3">
      <div className="flex flex-wrap items-center gap-2">
        <h2
          id={headingId}
          ref={headingRef}
          tabIndex={-1}
          className="text-sm font-semibold outline-none"
        >
          장비
        </h2>
        <span className="text-xs text-muted-foreground">({devices.length})</span>
        <Button
          size="sm"
          className="ml-auto"
          aria-expanded={formOpen}
          // 안내 때문에 열려 있을 때는 닫을 수 없습니다.
          disabled={needsThis}
          onClick={() => setAdding((open) => !open)}
        >
          새 장비
        </Button>
      </div>
      {/* 자리는 늘 있어, 글이 생기면 화면 읽기 프로그램이 읽어 줍니다. */}
      <p role="status" className="text-[13px] font-medium">
        {reverted ?? ""}
      </p>
      {needsThis && <p className="text-[13px] font-medium">{REGISTER_THIS_NOTE}</p>}
      {formOpen && (
        <NewDeviceForm
          key={formKey}
          startsAsThis={needsThis}
          refresh={refresh}
          reportError={reportError}
          onSaving={clearReverted}
          onSaved={showReverted}
          onDone={() => {
            setAdding(false);
            setFormKey((key) => key + 1);
          }}
        />
      )}
      {devices.length === 0 ? (
        <EmptyState>등록한 장비가 없습니다</EmptyState>
      ) : (
        <DeviceTable
          devices={devices}
          onEdit={setEditingName}
          onDelete={(name) => onDelete(name, clearReverted)}
        />
      )}
      {editing && (
        <DeviceEditDialog
          device={editing}
          refresh={refresh}
          reportError={reportError}
          onSaving={clearReverted}
          onSaved={showReverted}
          onClose={() => setEditingName(null)}
        />
      )}
    </section>
  );
}

function DeviceTable({
  devices,
  onEdit,
  onDelete,
}: {
  devices: DeviceView[];
  onEdit: (name: string) => void;
  onDelete: (name: string) => void;
}) {
  return (
    <Table>
      <TableHeader>
        <TableRow>
          <TableHead>이름</TableHead>
          <TableHead>종류</TableHead>
          <TableHead>구분</TableHead>
          <TableHead>ssh 별칭</TableHead>
          <TableHead>표시</TableHead>
          <TableHead>수정</TableHead>
          <TableHead>삭제</TableHead>
        </TableRow>
      </TableHeader>
      <TableBody>
        {devices.map((device) => {
          const reason = deleteBlockedReason(device);
          return (
            <TableRow key={device.name}>
              <TableCell className="font-medium">{device.name}</TableCell>
              <TableCell>{DEVICE_KIND_LABEL[device.kind]}</TableCell>
              <TableCell>
                <ScopeBadge scope={device.scope} />
              </TableCell>
              <TableCell>{device.ssh ?? "—"}</TableCell>
              <TableCell>
                <div className="flex flex-wrap gap-x-2 gap-y-0.5">
                  {device.isThis && <span>이 장비</span>}
                  {device.projects.length > 0 && <span>프로젝트 {device.projects.length}개</span>}
                  {device.items > 0 && <span>항목 {device.items}개</span>}
                </div>
              </TableCell>
              <TableCell>
                <Button
                  size="sm"
                  aria-label={`${device.name} 수정`}
                  onClick={() => onEdit(device.name)}
                >
                  수정
                </Button>
              </TableCell>
              <TableCell>
                <Button
                  size="sm"
                  variant="danger"
                  aria-label={`${device.name} 삭제`}
                  disabled={reason !== null}
                  title={reason ?? undefined}
                  onClick={() => onDelete(device.name)}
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

function NewDeviceForm({
  startsAsThis,
  refresh,
  reportError,
  onSaving,
  onSaved,
  onDone,
}: {
  // 이 장비가 아직 없으면 "이 장비입니다"를 켠 채로 시작합니다.
  startsAsThis: boolean;
  refresh: () => Promise<void>;
  reportError: (e: unknown) => void;
  // 보내기를 시작하는 그때 부릅니다. 값 검사에 걸려 보내지 않으면 부르지 않습니다.
  onSaving: () => void;
  // 등록한 답의 돌린 수(의견이 알리기만으로 돌아간 수)를 넘깁니다.
  onSaved: (count: number | undefined) => void;
  onDone: () => void;
}) {
  const [values, setValues] = useState<DeviceFormValues>({
    ...EMPTY_DEVICE_FORM,
    isThis: startsAsThis,
  });
  const [errors, setErrors] = useState<DeviceFormErrors>({});
  const { busy, serverError, submit, clearError } = useSubmit(refresh, reportError);

  function set<K extends keyof DeviceFormValues>(key: K, value: DeviceFormValues[K]) {
    setValues((current) => ({ ...current, [key]: value }));
  }

  async function onSubmit(event: FormEvent<HTMLFormElement>) {
    event.preventDefault();
    clearError();
    const found = deviceErrors(values);
    setErrors(found);
    if (Object.keys(found).length > 0) {
      focusFirstInvalid(event.currentTarget, ["name"], found);
      return;
    }
    // 등록이 끝나면 양식을 비웁니다. 거절되면 값을 그대로 두고 까닭을 양식 아래에 보입니다.
    onSaving();
    await submit(
      () => apiSend<DeviceSaved>("POST", "/api/devices", deviceRequest(values)),
      (saved) => {
        onSaved(saved.opinionsReverted);
        onDone();
      },
    );
  }

  return (
    <form onSubmit={(event) => void onSubmit(event)} noValidate className={formClass}>
      <div className="grid gap-3 sm:grid-cols-2">
        <DeviceFields values={values} errors={errors} lockedThis={false} onChange={set} />
      </div>
      <FormFooter busy={busy} serverError={serverError} label="장비 등록" />
    </form>
  );
}
