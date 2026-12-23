// 설정 화면의 추가 양식과 추천 구역이 함께 쓰는 조각입니다.
import { useEffect, useRef, type ComponentProps, type ReactNode } from "react";
import { Button } from "../../components/ui/button";
import { Field } from "../../components/Field";
import { Input } from "../../components/ui/input";
import { Select } from "../../components/ui/select";
import { Spinner } from "../../components/ui/spinner";
import { CONTAINER, CONTAINER_LABEL, DEVICE_KIND_LABEL, serversFor } from "../../lib/devices";
import type { DeviceFormErrors, DeviceFormValues } from "../../lib/settings";
import type { DeviceKind, DeviceView, Scope } from "../../types";

export const formClass = "space-y-3 rounded-lg border border-border bg-surface p-3";

// 화면 검사에서 걸렸을 때, 화면 순서상 첫 오류 칸으로 초점을 옮깁니다.
// 칸은 name 속성으로 찾습니다. 오류 표시(aria-invalid)는 다시 그린 뒤에야 붙으므로, 오류 목록으로 먼저 고릅니다.
export function focusFirstInvalid(
  form: HTMLFormElement,
  order: readonly string[],
  errors: Record<string, string | undefined>,
) {
  const first = order.find((name) => errors[name]);
  const control = first ? form.elements.namedItem(first) : null;
  if (control instanceof HTMLElement) control.focus();
}

// 추가 단추와, 서버가 돌려준 오류 문구(빨간 글)입니다.
// 서버 오류는 어느 칸 탓인지 알 수 없으므로, 문구에 초점을 옮겨 화면 읽기 프로그램이 바로 읽게 합니다.
// (tabIndex={-1}: Tab 키로는 닿지 않지만, 코드로 초점을 줄 수 있습니다)
// disabled면 보내는 중이 아니어도 단추를 끕니다. (예: 장비를 고르기 전)
export function FormFooter({
  busy,
  serverError,
  label,
  disabled,
}: {
  busy: boolean;
  serverError: string | null;
  label: string;
  disabled?: boolean;
}) {
  const errorRef = useRef<HTMLParagraphElement>(null);
  // deps [serverError]: 오류 문구가 새로 생길 때마다 돕니다. (보내기 전에 지워지므로 같은 문구가 또 나와도 돕니다)
  useEffect(() => {
    if (serverError) errorRef.current?.focus();
  }, [serverError]);

  return (
    <div className="space-y-2">
      <Button type="submit" variant="primary" disabled={busy || disabled}>
        {busy && <Spinner />}
        {label}
      </Button>
      {serverError && (
        <p
          ref={errorRef}
          tabIndex={-1}
          role="alert"
          className="text-[13px] break-words whitespace-pre-wrap text-sev-urgent outline-none"
        >
          {serverError}
        </p>
      )}
    </div>
  );
}

// 추천 구역의 빨간 글입니다. 목록을 불러오지 못한 까닭이나 동작(숨기기 등)이 거절된 까닭을 보입니다.
export function AlertText({ children }: { children: ReactNode }) {
  return (
    <p role="alert" className="text-[13px] break-words text-sev-urgent">
      {children}
    </p>
  );
}

// 추천 목록을 아직 불러오는 중이라는 글입니다.
export function LoadingText() {
  return (
    <p className="flex items-center gap-2 text-[13px] text-muted-foreground">
      <Spinner /> 불러오는 중…
    </p>
  );
}

// 구분(개인 / 회사)을 고르는 칸입니다. 프로젝트 양식과 추천 줄이 함께 씁니다.
export function ScopeSelect(props: Omit<ComponentProps<"select">, "children">) {
  return (
    <Select {...props}>
      <option value="personal">개인</option>
      <option value="company">회사</option>
    </Select>
  );
}

// 종류를 고르는 칸입니다. 빈 값은 "정하지 않음"입니다.
export function KindSelect(props: Omit<ComponentProps<"select">, "children">) {
  return (
    <Select {...props}>
      <option value="">정하지 않음</option>
      <option value="service">서비스</option>
      <option value="internal">내부</option>
    </Select>
  );
}

// 장비의 종류(개발 PC / 서버)를 고르는 칸입니다.
export function DeviceKindSelect(props: Omit<ComponentProps<"select">, "children">) {
  return (
    <Select {...props}>
      <option value="pc">{DEVICE_KIND_LABEL.pc}</option>
      <option value="server">{DEVICE_KIND_LABEL.server}</option>
    </Select>
  );
}

// 프로젝트가 떠 있는 곳을 고르는 칸입니다. 없음, 클라우드 컨테이너, 그리고 고른 구분과 같은 서버입니다.
// 값이 빈 글이면 "없음"입니다.
export function DeployedSelect({
  devices,
  scope,
  ...props
}: Omit<ComponentProps<"select">, "children"> & { devices: readonly DeviceView[]; scope: Scope }) {
  return (
    <Select {...props}>
      <option value="">없음</option>
      <option value={CONTAINER}>{CONTAINER_LABEL}</option>
      {serversFor(devices, scope).map((server) => (
        <option key={server.name} value={server.name}>
          {server.name}
        </option>
      ))}
    </Select>
  );
}

const SSH_LABEL = "ssh 별칭 (없으면 읽지 않습니다)";
const SSH_HINT =
  'system-ops를 켠 장비의 ~/.ssh/config에 적은 Host 이름입니다. 터미널에서 "ssh <별칭>"으로 들어갈 수 있어야 합니다.';
const THIS_DEVICE_SSH_HINT = "이 장비는 ssh 없이 바로 읽습니다.";

// 장비 양식의 칸들입니다. 새 장비 양식과 수정 대화상자가 함께 씁니다.
// 이 장비로 이미 정한 장비는 체크 칸을 켠 채 꺼 둘 수 없습니다. (표시를 푸는 길이 없습니다)
// 이 장비는 ssh 없이 바로 읽으므로, 체크 칸이 켜져 있으면 ssh 별칭 칸을 끕니다. (칸의 글은 남겨 두고 보내지 않습니다)
export function DeviceFields({
  values,
  errors,
  lockedThis,
  onChange,
}: {
  values: DeviceFormValues;
  errors: DeviceFormErrors;
  lockedThis: boolean;
  onChange: <K extends keyof DeviceFormValues>(key: K, value: DeviceFormValues[K]) => void;
}) {
  return (
    <>
      <Field label="이름" error={errors.name}>
        <Input value={values.name} onChange={(e) => onChange("name", e.target.value)} name="name" />
      </Field>
      <Field label="종류">
        <DeviceKindSelect
          value={values.kind}
          onChange={(e) => onChange("kind", e.target.value as DeviceKind)}
        />
      </Field>
      <Field label="구분">
        <ScopeSelect
          value={values.scope}
          onChange={(e) => onChange("scope", e.target.value as Scope)}
        />
      </Field>
      <Field label={SSH_LABEL} hint={values.isThis ? THIS_DEVICE_SSH_HINT : SSH_HINT}>
        <Input
          value={values.ssh}
          onChange={(e) => onChange("ssh", e.target.value)}
          disabled={values.isThis}
          name="ssh"
        />
      </Field>
      <label className="flex items-center gap-2 text-[13px]">
        <input
          type="checkbox"
          checked={values.isThis}
          disabled={lockedThis}
          onChange={(e) => onChange("isThis", e.target.checked)}
          className="size-4 accent-accent"
        />
        <span className="font-medium">이 장비입니다</span>
      </label>
    </>
  );
}
