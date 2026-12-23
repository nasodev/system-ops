import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Field } from "./Field";
import { Input } from "./ui/input";

describe("Field", () => {
  it("ties the hint to the field for screen readers", () => {
    render(
      <>
        <Field label="명령 (없으면 이름)" hint="경로를 적으면 그 장비에 있는 경로입니다.">
          <Input />
        </Field>
        <Field
          label="이름"
          error="이름을 입력하세요"
          hint="경로를 적으면 그 장비에 있는 경로입니다."
        >
          <Input />
        </Field>
        <Field label="원격 이름 (없으면 origin)">
          <Input />
        </Field>
      </>,
    );

    // 이름표로 정확히 찾히므로 도움말은 이름표 밖에 있습니다.
    const command = screen.getByLabelText("명령 (없으면 이름)");
    expect(command).toHaveAccessibleDescription("경로를 적으면 그 장비에 있는 경로입니다.");
    expect(command).not.toHaveAttribute("aria-invalid");

    // 오류 글과 도움말이 함께 있으면 오류 글이 먼저입니다.
    const name = screen.getByLabelText("이름");
    expect(name).toHaveAttribute("aria-invalid", "true");
    const ids = (name.getAttribute("aria-describedby") ?? "").split(" ");
    expect(ids.map((id) => document.getElementById(id)?.textContent)).toEqual([
      "이름을 입력하세요",
      "경로를 적으면 그 장비에 있는 경로입니다.",
    ]);

    // 둘 다 없으면 속성도 없습니다.
    const remote = screen.getByLabelText("원격 이름 (없으면 origin)");
    expect(remote).not.toHaveAttribute("aria-describedby");
    expect(remote).not.toHaveAttribute("aria-invalid");
  });
});
