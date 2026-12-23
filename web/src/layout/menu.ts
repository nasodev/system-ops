// 왼쪽 메뉴의 목록과, 주소의 해시(#projects 등)를 메뉴로 바꾸는 규칙입니다.
import type { Menu } from "../types";

export type PageId = "programs" | "plugins" | "projects" | "settings";

export type MenuItem = {
  id: PageId;
  label: string;
  // 이 메뉴에 속하는 finding의 menu 값입니다. 설정 화면은 결과가 없어 null입니다.
  menu: Menu | null;
};

export const MENU_ITEMS: readonly MenuItem[] = [
  { id: "programs", label: "1. 프로그램 관리", menu: "program" },
  { id: "plugins", label: "2. 플러그인 관리", menu: "plugin" },
  { id: "projects", label: "3. 프로젝트 관리", menu: "project" },
  { id: "settings", label: "등록", menu: null },
];

export const DEFAULT_PAGE: PageId = "projects";

// "#plugins" → "plugins". 모르는 값이나 빈 해시(토큰을 읽고 지운 뒤 포함)는 기본 화면입니다.
export function pageFromHash(hash: string): PageId {
  const id = hash.replace(/^#/, "");
  return MENU_ITEMS.find((item) => item.id === id)?.id ?? DEFAULT_PAGE;
}
