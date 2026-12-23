// 등록 화면 위쪽의 안내 띠가 드는 서버 이름을 봅니다.
import { act, renderHook } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { PageId } from "../layout/menu";
import { useRegisterGuide } from "./useRegisterGuide";

describe("useRegisterGuide", () => {
  it("keeps the server only on the settings page and clears it on leaving", () => {
    const start: { page: PageId } = { page: "programs" };
    const { result, rerender } = renderHook(({ page }) => useRegisterGuide(page), {
      initialProps: start,
    });

    // 아직 프로그램 화면이라 이름이 보이지 않습니다.
    act(() => result.current.show("demo-home"));
    expect(result.current.server).toBeNull();

    // 등록 화면으로 옮기면 보입니다.
    rerender({ page: "settings" });
    expect(result.current.server).toBe("demo-home");

    // 떠났다가 돌아오면 없습니다.
    rerender({ page: "programs" });
    expect(result.current.server).toBeNull();
    rerender({ page: "settings" });
    expect(result.current.server).toBeNull();

    // 다시 건네고 옮기면 보이고, 닫으면 없습니다.
    rerender({ page: "programs" });
    act(() => result.current.show("demo-home"));
    rerender({ page: "settings" });
    expect(result.current.server).toBe("demo-home");
    act(() => result.current.dismiss());
    expect(result.current.server).toBeNull();
  });
});
