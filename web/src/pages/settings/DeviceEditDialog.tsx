import { useState, type FormEvent } from "react";
import { apiSend } from "../../api";
import { Button } from "../../components/ui/button";
import { Dialog } from "../../components/ui/dialog";
import {
  deviceEditRequest,
  deviceErrors,
  deviceValuesOf,
  type DeviceFormErrors,
  type DeviceFormValues,
} from "../../lib/settings";
import type { DeviceSaved, DeviceView } from "../../types";
import { DeviceFields, FormFooter, focusFirstInvalid } from "./FormParts";
import { useSubmit } from "./useSubmit";

// 등록한 장비의 이름·종류·구분·ssh 별칭을 고치고, 이 장비로 정하는 대화상자입니다.
// 양식 값은 열릴 때의 값으로 한 번만 정합니다. (이 대화상자는 열릴 때마다 새로 그려집니다)
export function DeviceEditDialog({
  device,
  refresh,
  reportError,
  onSaving,
  onSaved,
  onClose,
}: {
  device: DeviceView;
  refresh: () => Promise<void>;
  reportError: (e: unknown) => void;
  // 보내기를 시작하는 그때 부릅니다. 값 검사에 걸리거나 바뀐 것이 없어 보내지 않으면 부르지 않습니다.
  onSaving: () => void;
  // 저장한 답의 돌린 수(의견이 알리기만으로 돌아간 수)를 넘깁니다.
  onSaved: (count: number | undefined) => void;
  onClose: () => void;
}) {
  const [values, setValues] = useState<DeviceFormValues>(() => deviceValuesOf(device));
  const [errors, setErrors] = useState<DeviceFormErrors>({});
  const { busy, serverError, submit, clearError } = useSubmit(refresh, reportError);
  // 이름을 고쳐도 주소에는 열릴 때의 이름을 씁니다.
  const url = `/api/devices/${encodeURIComponent(device.name)}`;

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
    const request = deviceEditRequest(device, values);
    // 바뀐 것이 없으면 보낼 것도 없습니다.
    if (Object.keys(request).length === 0) {
      onClose();
      return;
    }
    onSaving();
    await submit(
      () => apiSend<DeviceSaved>("PUT", url, request),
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
      title="장비 수정"
      description={device.name}
      footer={
        <Button onClick={onClose} disabled={busy}>
          취소
        </Button>
      }
    >
      <form onSubmit={(event) => void onSubmit(event)} noValidate className="space-y-3">
        <DeviceFields values={values} errors={errors} lockedThis={device.isThis} onChange={set} />
        <FormFooter busy={busy} serverError={serverError} label="저장" />
      </form>
    </Dialog>
  );
}
