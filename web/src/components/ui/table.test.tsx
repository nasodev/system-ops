import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { Table, TableBody, TableCell, TableRow } from "./table";

describe("Table", () => {
  it("is its own positioned scroll box, so absolute cell content cannot widen the page", () => {
    render(
      <Table>
        <TableBody>
          <TableRow>
            <TableCell>
              변경 2<span className="sr-only">git 문제: 커밋하지 않은 변경이 있습니다</span>
            </TableCell>
          </TableRow>
        </TableBody>
      </Table>,
    );
    // sr-only는 position:absolute입니다. 스크롤 상자가 relative가 아니면 그 글은 상자를 건너뛰어
    // 페이지 기준으로 놓이고, 400px 화면에서 페이지 전체에 가로 스크롤을 만듭니다.
    const box = screen.getByRole("table").parentElement;
    expect(box).toHaveClass("overflow-x-auto", "relative");
  });
});
