import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Button } from "./button";

// jsdom은 CSS를 입히지 않으므로 모양 대신 class 이름을 봅니다. (펼친 단추의 눌린 모양은 눈으로도 확인합니다)
describe("Button", () => {
  it("기본(secondary) 단추는 펼쳤을 때(aria-expanded) 눌린 모양의 class를 갖는다", () => {
    render(<Button aria-expanded>새 도구</Button>);
    expect(screen.getByRole("button", { name: "새 도구" })).toHaveClass(
      "aria-expanded:border-accent/50",
      "aria-expanded:bg-accent/10",
    );
  });

  it("다른 변형에는 눌린 모양이 없다", () => {
    render(<Button variant="primary">등록</Button>);
    expect(screen.getByRole("button", { name: "등록" }).className).not.toContain("aria-expanded:");
  });
});
