import { describe, expect, it } from "vitest";
import type { UpdateOutcome } from "../api";
import { deviceView, programRow } from "../test/fixtures";
import type { UpdateBranch } from "../types";
import {
  LATE_GUIDE,
  LOST_TEXT,
  NO_UPDATES,
  hasUpdateLine,
  showsUpdateButton,
  updateConfirm,
  updateKey,
  updateNote,
  type UpdateNote,
  type UpdatesApi,
} from "./update";

const ROW = programRow({ version: "2.1.98", latest: "2.1.101" });
const KEY = updateKey("demo-mini", "claude");
const DONE_NOTE: UpdateNote = {
  text: "2.1.98 → 2.1.100 올림 · 표와 업데이트 기록은 지금 점검 뒤에 바뀝니다",
  role: "status",
  done: true,
  tone: "plain",
};
const withNotes = (...notes: [string, UpdateNote][]): UpdatesApi => ({
  ...NO_UPDATES,
  notes: new Map(notes),
});

describe("update", () => {
  it("the key tells devices apart", () => {
    expect(updateKey("demo-mini", "claude")).toBe(KEY);
    expect(updateKey("demo-book", "claude")).not.toBe(KEY);
    // 장비와 이름의 글자가 섞여도 겹치지 않습니다.
    expect(updateKey("demo a", "b")).not.toBe(updateKey("demo", "a b"));
    expect(updateKey("demo/a", "b")).not.toBe(updateKey("demo", "a/b"));
    expect(updateKey('demo","a', "b")).not.toBe(updateKey("demo", 'a","b'));
  });

  it("the button shows only on a row that offers it, on a table that is not dimmed, with no 올림 left", () => {
    expect(showsUpdateButton(ROW, false, NO_UPDATES)).toBe(true);
    expect(showsUpdateButton({ ...ROW, update: null }, false, NO_UPDATES)).toBe(false);
    expect(showsUpdateButton(ROW, true, NO_UPDATES)).toBe(false); // 조건 4
    expect(showsUpdateButton(ROW, false, withNotes([KEY, DONE_NOTE]))).toBe(false); // 조건 5
    // 올림이 아닌 결과와 다른 장비의 올림은 감추지 않습니다. 도는 줄의 단추도 그대로입니다(돌림 표시는 그리는 쪽).
    expect(
      showsUpdateButton(
        ROW,
        false,
        withNotes([KEY, { ...DONE_NOTE, role: "alert", done: false, tone: "error" }]),
      ),
    ).toBe(true);
    expect(
      showsUpdateButton(ROW, false, withNotes([updateKey("demo-book", "claude"), DONE_NOTE])),
    ).toBe(true);
    expect(showsUpdateButton(ROW, false, { ...NO_UPDATES, running: KEY, busy: true })).toBe(true);
  });

  it("a row has a line when it is running or has a note left", () => {
    expect(hasUpdateLine({ ...NO_UPDATES, running: KEY, busy: true }, KEY)).toBe(true);
    expect(hasUpdateLine(withNotes([KEY, DONE_NOTE]), KEY)).toBe(true);
    expect(hasUpdateLine(NO_UPDATES, KEY)).toBe(false);
    // 다른 줄이 도는 것은 이 줄의 줄이 아닙니다.
    const other = updateKey("demo-book", "claude");
    expect(hasUpdateLine({ ...NO_UPDATES, running: other, busy: true }, KEY)).toBe(false);
  });

  it("the confirm text names the kind, the scope and the way in", () => {
    const picked =
      "나온 지 3일이 지난 가장 새 버전(급한 취약점을 고친 버전은 3일을 기다리지 않음). 누른 뒤에 정합니다";
    const mini = deviceView({
      name: "demo-mini",
      kind: "pc",
      scope: "personal",
      ssh: "demo-mini-alias",
    });
    expect(updateConfirm(ROW, mini)).toEqual({
      lead: "demo-mini(개발 PC · 개인)의 claude를 올립니다.",
      rows: [
        ["지금 깔린 버전", "2.1.98"],
        ["올릴 버전", picked],
        ["점검이 본 최신", "2.1.101"],
      ],
      ending: "ssh 별칭 demo-mini-alias로 들어가 올립니다. 몇 분 걸릴 수 있습니다.",
    });
    const server = deviceView({
      name: "demo-mini",
      kind: "server",
      scope: "company",
      ssh: "demo-mini-alias",
    });
    expect(updateConfirm(ROW, server).lead).toBe("demo-mini(서버 · 회사)의 claude를 올립니다.");
    const here = deviceView({
      name: "demo-mini",
      kind: "pc",
      scope: "personal",
      isThis: true,
      ssh: "demo-mini-alias",
    });
    expect(updateConfirm(ROW, here).ending).toBe(
      "이 장비에서 바로 올립니다. 몇 분 걸릴 수 있습니다.",
    );
    // 없는 값은 알 수 없음입니다. 장비 이름은 줄의 것을 씁니다.
    const bare = updateConfirm({ ...ROW, version: null, latest: null }, undefined);
    expect(bare).toEqual({
      lead: "demo-mini(알 수 없음 · 알 수 없음)의 claude를 올립니다.",
      rows: [
        ["지금 깔린 버전", "알 수 없음"],
        ["올릴 버전", picked],
        ["점검이 본 최신", "알 수 없음"],
      ],
      ending: "ssh 별칭 알 수 없음로 들어가 올립니다. 몇 분 걸릴 수 있습니다.",
    });
  });

  it("each branch gets its text, its guidance and its role", () => {
    const note = (branch: UpdateBranch, text: string) =>
      updateNote({ kind: "result", result: { branch, text } });
    expect(note("done", "2.1.98 → 2.1.100 올림")).toEqual(DONE_NOTE);
    expect(note("skipped", "올리지 않음 (올려도 됨이 아님)")).toEqual({
      text: "올리지 않음 (올려도 됨이 아님)",
      role: "status",
      done: false,
      tone: "plain",
    });
    expect(note("blocked", "하지 못함 (설정을 다시 읽지 못함)")).toEqual({
      text: "하지 못함 (설정을 다시 읽지 못함)",
      role: "alert",
      done: false,
      tone: "blocked",
    });
    expect(note("failed", "실패 (종료 코드 1)")).toEqual({
      text: "실패 (종료 코드 1) · 오류 글은 화면에 보이지 않습니다. 안내의 명령을 터미널에서 치면 보입니다",
      role: "alert",
      done: false,
      tone: "error",
    });
    expect(note("unknown", "결과를 모름 (끊김. 장비에서 계속 돌 수 있음)")).toEqual({
      text: "결과를 모름 (끊김. 장비에서 계속 돌 수 있음) · 몇 분 뒤 지금 점검을 누르면 업데이트 기록에 보입니다",
      role: "alert",
      done: false,
      tone: "error",
    });
  });

  it("each ending gets the tone it is drawn in, with its role and done", () => {
    // 올리지 않음, 하지 못함, 실패는 달라 보이게 그립니다(설계 7.6). 결과를 모름과 오류 셋은 실패와 같은 꼴입니다.
    const cases: [UpdateOutcome, UpdateNote["tone"], UpdateNote["role"], boolean][] = [
      [{ kind: "result", result: { branch: "done", text: "x" } }, "plain", "status", true],
      [{ kind: "result", result: { branch: "skipped", text: "x" } }, "plain", "status", false],
      [{ kind: "result", result: { branch: "blocked", text: "x" } }, "blocked", "alert", false],
      [{ kind: "result", result: { branch: "failed", text: "x" } }, "error", "alert", false],
      [{ kind: "result", result: { branch: "unknown", text: "x" } }, "error", "alert", false],
      [{ kind: "late" }, "error", "alert", false],
      [{ kind: "lost" }, "error", "alert", false],
      [{ kind: "refused", status: 409, message: "x" }, "error", "alert", false],
    ];
    for (const [outcome, tone, role, done] of cases) {
      const note = updateNote(outcome);
      expect([note.tone, note.role, note.done], JSON.stringify(outcome)).toEqual([
        tone,
        role,
        done,
      ]);
    }
  });

  it("the late error, the lost request and a refusal get their texts", () => {
    expect(LATE_GUIDE).toBe(
      "올리기가 시작된 뒤에 난 오류일 수 있습니다. 몇 분 뒤 지금 점검을 누르면 업데이트 기록에 보입니다. 점검이 그 장비를 읽었는데도 기록에 새 줄이 없으면 실행하지 않은 것입니다. 그 장비에 닿지 못했거나 읽지 못했으면 아직 알 수 없습니다",
    );
    expect(LOST_TEXT).toBe(
      "결과를 받지 못했습니다. 몇 분 뒤 지금 점검을 누르면 업데이트 기록에 보입니다. 점검이 그 장비를 읽었는데도 기록에 새 줄이 없으면 실행하지 않은 것입니다. 그 장비에 닿지 못했거나 읽지 못했으면 아직 알 수 없습니다.",
    );
    expect(updateNote({ kind: "late" })).toEqual({
      text: `올리지 못했습니다: 내부 오류 · ${LATE_GUIDE}`,
      role: "alert",
      done: false,
      tone: "error",
    });
    expect(updateNote({ kind: "lost" })).toEqual({
      text: LOST_TEXT,
      role: "alert",
      done: false,
      tone: "error",
    });
    const busy = "올리기가 이미 돌고 있습니다. 끝난 뒤에 다시 누르세요";
    expect(updateNote({ kind: "refused", status: 409, message: busy })).toEqual({
      text: busy,
      role: "alert",
      done: false,
      tone: "error",
    });
  });
});
