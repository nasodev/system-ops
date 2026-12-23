import { screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";
import { EMPTY_CONFIG } from "../../test/fakeServer";
import { renderSettings } from "../../test/settingsHarness";

function identitySection() {
  return screen.getByRole("region", { name: "개인 계정" });
}

describe("IdentitySection", () => {
  it("adds a login and shows the refusal when one in use is removed", async () => {
    const user = userEvent.setup();
    let logins = ["demo", "acme"];
    const refusal = "개인 계정 acme을(를) 쓰는 프로젝트가 있어 뺄 수 없습니다: demo-old";
    const { bodies, writes, calls } = renderSettings(
      () => ({ ...EMPTY_CONFIG, identity: { personalGithubLogins: logins } }),
      (method, path, body) => {
        if (method === "POST" && path === "/api/identity/logins") {
          logins = [...logins, (body as { login: string }).login];
          return { status: 204 };
        }
        if (method === "DELETE" && path === "/api/identity/logins/acme") {
          return { status: 400, body: { error: refusal } };
        }
        if (method === "DELETE" && path.startsWith("/api/identity/logins/")) {
          logins = logins.filter((l) => l !== decodeURIComponent(path.split("/").pop() ?? ""));
          return { status: 204 };
        }
      },
    );
    const section = within(identitySection());
    expect(
      section.getByText("원격 주소의 주인이 여기 있는 저장소만 개인으로 등록할 수 있습니다."),
    ).toBeInTheDocument();
    expect(section.getByText("demo")).toBeInTheDocument();
    expect(section.getByText("acme")).toBeInTheDocument();

    // 더하기: 목록에 나타나고, 추천도 다시 불러옵니다. (추정한 구분이 바뀔 수 있습니다)
    const reads = () => calls.filter((c) => c === "GET /api/suggestions").length;
    await waitFor(() => expect(reads()).toBe(1));
    await user.type(section.getByLabelText("개인 계정 이름"), "example");
    await user.click(section.getByRole("button", { name: "더하기" }));
    expect(await section.findByText("example")).toBeInTheDocument();
    expect(section.getByLabelText("개인 계정 이름")).toHaveValue("");
    await waitFor(() => expect(reads()).toBe(2));
    expect(bodies()[0].body).toEqual({ login: "example" });

    // 쓰고 있는 계정을 빼려 하면 서버의 글이 목록 옆에 보이고 목록은 그대로입니다.
    await user.click(section.getByRole("button", { name: "개인 계정 빼기: acme" }));
    expect(await section.findByText(refusal)).toHaveClass("text-sev-urgent");
    expect(section.getByText("acme")).toBeInTheDocument();

    // 쓰지 않는 계정은 빠집니다. 이름은 주소에 안전하게 넣습니다.
    await user.click(section.getByRole("button", { name: "개인 계정 빼기: demo" }));
    await waitFor(() => expect(section.queryByText("demo")).not.toBeInTheDocument());
    expect(writes()).toEqual([
      "POST /api/identity/logins",
      "DELETE /api/identity/logins/acme",
      "DELETE /api/identity/logins/demo",
    ]);
    // 지난 거절 글은 다음 동작에서 사라집니다.
    expect(section.queryByText(refusal)).not.toBeInTheDocument();
  });

  it("asks for a name before adding", async () => {
    const user = userEvent.setup();
    const { writes } = renderSettings(() => EMPTY_CONFIG);
    const section = within(identitySection());
    await user.click(section.getByRole("button", { name: "더하기" }));
    expect(section.getByText("이름을 입력하세요")).toBeInTheDocument();
    expect(writes()).toEqual([]);
  });

  // 양식 아래의 서버 오류도 여러 줄이면 줄바꿈과 앞 공백을 살려 보입니다. (멈춘 설정의 글이 여기에도 옵니다)
  it("keeps the line breaks of a server error under the form", async () => {
    const user = userEvent.setup();
    const text = "첫 줄입니다.\n   둘째 줄은 공백 셋으로 시작합니다.";
    renderSettings(
      () => EMPTY_CONFIG,
      (method, path) => {
        if (method === "POST" && path === "/api/identity/logins") {
          return { status: 500, body: { error: text } };
        }
      },
    );
    const section = within(identitySection());
    await user.type(section.getByLabelText("개인 계정 이름"), "demo");
    await user.click(section.getByRole("button", { name: "더하기" }));
    const alert = await section.findByRole("alert");
    expect(alert).toHaveClass("whitespace-pre-wrap");
    expect(alert.textContent).toBe(text);
  });
});
