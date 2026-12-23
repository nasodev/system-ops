// [Q1] 등록하지 않은 줄의 등록 칸을 고르는 함수와 두 요청의 주소·본문을 봅니다.
import { describe, expect, it } from "vitest";
import { projectView, unregisteredDeploy } from "../test/fixtures";
import type { UnregisteredDeploy } from "../types";
import {
  candidateRemote,
  deployedRequest,
  firstName,
  otherRepository,
  projectPath,
  registerGuideText,
  registerRequest,
  unregisteredAction,
  type UnregisteredAction,
} from "./deployActions";

describe("deployActions", () => {
  it("makes a remote only for github.com and a plain owner/name", () => {
    const cases: [string | null, string | null, string | null][] = [
      ["github.com", "demo/demo-shop", "https://github.com/demo/demo-shop.git"],
      ["github.com", "team/sub/repo", "https://github.com/team/sub/repo.git"],
      ["GitHub.com", "demo/demo-shop", null],
      ["gitlab.example.com", "demo/demo-shop", null],
      ["github.com.example.com", "demo/demo-shop", null],
      ["demo-alias", "demo/demo-shop", null],
      [null, "demo/demo-shop", null],
      ["github.com", "demo/..", null],
      ["github.com", "demo/./demo-x", null],
      ["github.com", "../demo", null],
      ["github.com", "demo", null],
      ["github.com", "demo/", null],
      ["github.com", "demo//x", null],
      ["github.com", "demo/demo shop", null],
      ["github.com", "demo/<x>", null],
      ["github.com", "demo:x/y", null],
      ["github.com", "javascript:alert(1)", null],
      ["github.com", null, null],
    ];
    for (const [repoHost, repo, remote] of cases) {
      expect(candidateRemote({ repoHost, repo }), `${repoHost} ${repo}`).toBe(remote);
    }
  });

  it("picks the action of each unregistered row", () => {
    const photos = projectView({
      name: "demo-photos",
      remote: "git@github.com:demo/demo-photos.git",
    });
    const projects = [photos, projectView({ name: "demo-a" }), projectView({ name: "demo-b" })];
    const cases: [string, UnregisteredDeploy, UnregisteredAction][] = [
      [
        "unsorted bundle before one project",
        unregisteredDeploy({ unread: "timeout", sameRepoAs: ["demo-photos"] }),
        { kind: "none" },
      ],
      [
        "one project of the same repository",
        unregisteredDeploy({ sameRepoAs: ["demo-photos"] }),
        { kind: "mark", project: photos },
      ],
      [
        "one project before the parent folder",
        unregisteredDeploy({ repoFromParent: true, sameRepoAs: ["demo-photos"] }),
        { kind: "mark", project: photos },
      ],
      [
        "several projects",
        unregisteredDeploy({ sameRepoAs: ["demo-a", "demo-b"] }),
        { kind: "many", names: ["demo-a", "demo-b"] },
      ],
      [
        "parent folder without a project",
        unregisteredDeploy({ repoFromParent: true }),
        { kind: "settings", reason: "parent" },
      ],
      [
        "parent folder whose project is gone",
        unregisteredDeploy({ repoFromParent: true, sameRepoAs: ["demo-gone"] }),
        { kind: "settings", reason: "parent" },
      ],
      [
        "github.com repository",
        unregisteredDeploy(),
        { kind: "register", remote: "https://github.com/demo/demo-shop.git" },
      ],
      [
        "only names no longer in the settings",
        unregisteredDeploy({ sameRepoAs: ["demo-gone"] }),
        { kind: "register", remote: "https://github.com/demo/demo-shop.git" },
      ],
      [
        "no repository",
        unregisteredDeploy({ repo: null, repoHost: null }),
        { kind: "settings", reason: "no-repo" },
      ],
      ["no host", unregisteredDeploy({ repoHost: null }), { kind: "settings", reason: "host" }],
      [
        "other host",
        unregisteredDeploy({ repoHost: "gitlab.example.com" }),
        { kind: "settings", reason: "host" },
      ],
      [
        "dot segment",
        unregisteredDeploy({ repo: "demo/.." }),
        { kind: "settings", reason: "repo-form" },
      ],
      [
        "parent folder before no repository",
        unregisteredDeploy({ repoFromParent: true, repo: null, repoHost: null }),
        { kind: "settings", reason: "parent" },
      ],
    ];
    for (const [label, row, action] of cases) {
      expect(unregisteredAction(row, projects), label).toEqual(action);
    }
  });

  it("builds the two request bodies and checks the register answer", () => {
    expect(projectPath("demo-photos")).toBe("/api/projects/demo-photos");
    expect(projectPath("demo 블로그")).toBe("/api/projects/demo%20%EB%B8%94%EB%A1%9C%EA%B7%B8");
    expect(deployedRequest("demo-home")).toStrictEqual({ deployed: "demo-home" });

    const remote = "https://github.com/demo/demo-shop.git";
    expect(registerRequest({ remote, name: " demo-shop ", path: "  " }, "demo-home")).toStrictEqual(
      {
        remote: "https://github.com/demo/demo-shop.git",
        name: "demo-shop",
        scope: "personal",
        deployed: "demo-home",
      },
    );
    expect(
      registerRequest({ remote, name: "demo-shop", path: "~/dev/demo-shop" }, "demo-home"),
    ).toStrictEqual({
      path: "~/dev/demo-shop",
      name: "demo-shop",
      scope: "personal",
      deployed: "demo-home",
    });

    // 이름 칸의 처음 값은 repo의 마지막 "/" 뒤입니다.
    expect(firstName("demo/demo-shop")).toBe("demo-shop");
    expect(firstName("team/sub/repo")).toBe("repo");

    // 폴더로 등록한 답이 후보와 다른 저장소인지 봅니다. 답에 원격이 없으면 다른 저장소로 봅니다.
    const shop = unregisteredDeploy();
    const answer = (remote: string | undefined) => projectView({ name: "demo-shop", remote });
    expect(otherRepository(shop, answer("git@github.com:Demo/demo-shop.git"))).toBe(false);
    expect(otherRepository(shop, answer("https://github.com/demo/other.git"))).toBe(true);
    expect(otherRepository(shop, answer(undefined))).toBe(true);
  });

  it("writes the register guide with the server name", () => {
    expect(registerGuideText("demo-home")).toBe(
      "demo-home에 떠 있는 것을 등록하는 길은 둘입니다. 이미 등록한 개인 프로젝트의 것이면 아래 프로젝트 표에서 그 프로젝트의 수정을 눌러 떠 있는 곳을 이 서버로 고릅니다. 아직 등록하지 않은 프로젝트면 새 프로젝트에서 이 맥에 받아 둔 폴더를 적고 구분은 개인, 떠 있는 곳은 이 서버를 고릅니다.",
    );
  });
});
