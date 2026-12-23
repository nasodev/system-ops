import { useEffect, useRef, useState } from "react";
import { Button } from "./ui/button";

type Note = "copied" | "selected" | null;

const NOTE_TEXT = {
  copied: "복사했습니다",
  selected: "선택했습니다. ⌘C로 복사하세요",
};

// 안내 명령을 고정폭 상자에 보이고, 복사 단추를 붙입니다. 명령을 실행하지는 않습니다.
export function CopyCommand({ text }: { text: string }) {
  const [note, setNote] = useState<Note>(null);
  // useRef: 화면에 그려진 <code> 요소를 가리킵니다. 복사에 실패했을 때 글을 선택하는 데 씁니다.
  const codeRef = useRef<HTMLElement>(null);

  // 안내 문구는 2초 뒤에 지웁니다.
  // (useEffect: note가 바뀔 때마다 돌고, 돌려주는 함수가 정리(타이머 취소)를 맡습니다)
  useEffect(() => {
    if (!note) return;
    const id = setTimeout(() => setNote(null), 2000);
    return () => clearTimeout(id);
  }, [note]);

  // 클립보드에 쓰지 못하면(권한 없음 등) 글을 선택해 두어, 사용자가 직접 복사할 수 있게 합니다.
  function selectText() {
    const code = codeRef.current;
    if (!code) return;
    const range = document.createRange();
    range.selectNodeContents(code);
    const selection = window.getSelection();
    selection?.removeAllRanges();
    selection?.addRange(range);
    setNote("selected");
  }

  // 클릭 안에서 바로 writeText를 부릅니다. (브라우저는 사용자 동작 안에서만 복사를 허용합니다)
  function copy() {
    // navigator.clipboard가 없는 환경도 있어, 없으면 곧바로 선택으로 대신합니다.
    if (!navigator.clipboard) {
      selectText();
      return;
    }
    navigator.clipboard.writeText(text).then(
      () => setNote("copied"),
      () => selectText(),
    );
  }

  return (
    <span className="inline-flex items-center gap-2">
      <code
        ref={codeRef}
        className="max-w-[22rem] min-w-0 rounded border border-border bg-muted px-2 py-1 font-mono text-xs break-words whitespace-pre-wrap select-all"
      >
        {text}
      </code>
      <Button size="sm" onClick={copy}>
        복사
      </Button>
      {/* role=status: 화면 읽기 프로그램이 결과를 읽어 줍니다. 자리는 항상 있어 줄이 흔들리지 않습니다. */}
      <span role="status" className="text-[11px] text-ok">
        {note ? NOTE_TEXT[note] : ""}
      </span>
    </span>
  );
}
