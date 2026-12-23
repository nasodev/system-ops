import { clsx, type ClassValue } from "clsx";

// 여러 class 이름을 하나로 합칩니다. 조건부로도 씁니다: cn("px-2", selected && "font-semibold")
// 주의: 겹치는 class(px-2와 px-4)를 골라 주지는 않습니다. 모양을 바꾸려면 className 대신 변형(variant)을 더하세요.
export function cn(...inputs: ClassValue[]): string {
  return clsx(inputs);
}
