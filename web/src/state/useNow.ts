// 지금 시각입니다. 정해진 간격마다 바뀌어, "3분 전" 같은 글이 저절로 새로 고쳐집니다.
import { useEffect, useState } from "react";

export function useNow(intervalMs = 60_000): Date {
  const [now, setNow] = useState(() => new Date());

  // 간격이 바뀌면 타이머를 다시 겁니다. (deps [intervalMs]) 화면이 떨어지면 정리 함수가 타이머를 멈춥니다.
  useEffect(() => {
    const timer = setInterval(() => setNow(new Date()), intervalMs);
    return () => clearInterval(timer);
  }, [intervalMs]);

  return now;
}
