// [Q1] 등록하지 않은 것의 등록 칸: 어느 것을 그릴지와 두 요청의 주소·본문입니다.
import type { AddProjectRequest, EditProjectRequest } from "../api";
import type { ProjectView, UnregisteredDeploy } from "../types";
import { repoOf, sameRepoNames } from "./deploy";
import { orNull } from "./settings";

// 등록 창이 채우는 주소의 호스트입니다. 서버가 보낸 글로 호스트를 만들지 않습니다.
export const REMOTE_HOST = "github.com";

const REPO_FORM = /^[A-Za-z0-9._-]+(\/[A-Za-z0-9._-]+)+$/;

// 등록 창에 채울 원격 주소입니다. 호스트가 글자 그대로 github.com이고 저장소 글이 단순한 꼴일 때만 만듭니다.
export function candidateRemote(row: Pick<UnregisteredDeploy, "repo" | "repoHost">): string | null {
  if (row.repoHost !== REMOTE_HOST || row.repo === null) return null;
  if (!REPO_FORM.test(row.repo)) return null;
  if (row.repo.split("/").some((part) => part === "." || part === "..")) return null;
  return `https://${REMOTE_HOST}/${row.repo}.git`;
}

// 등록 창을 열지 않고 등록 화면으로 보내는 까닭입니다.
export type SettingsReason = "parent" | "no-repo" | "host" | "repo-form";

// 까닭마다 등록 화면으로 위에 적는 글입니다.
export const SETTINGS_REASON_TEXT: Record<SettingsReason, string> = {
  parent: "위쪽 폴더의 저장소에서 읽은 것이라 여기서 바로 등록하지 않습니다.",
  "no-repo": "저장소를 알 수 없어 여기서 바로 등록하지 않습니다.",
  host: "저장소의 호스트가 github.com이 아니라 여기서 바로 등록하지 않습니다.",
  "repo-form": "저장소 이름이 단순한 꼴이 아니라 여기서 바로 등록하지 않습니다.",
};

export type UnregisteredAction =
  | { kind: "none" }
  | { kind: "mark"; project: ProjectView }
  | { kind: "many"; names: string[] }
  | { kind: "settings"; reason: SettingsReason }
  | { kind: "register"; remote: string };

// 등록하지 않은 줄의 등록 칸에 무엇을 그릴지 고릅니다. 위에서부터 처음 맞는 것입니다.
export function unregisteredAction(
  row: UnregisteredDeploy,
  projects: readonly ProjectView[],
): UnregisteredAction {
  if (row.unread !== null) return { kind: "none" };
  const names = sameRepoNames(row, projects);
  if (names.length === 1) {
    const project = projects.find((p) => p.name === names[0]);
    if (project !== undefined) return { kind: "mark", project };
  }
  if (names.length >= 2) return { kind: "many", names };
  if (row.repoFromParent) return { kind: "settings", reason: "parent" };
  const remote = candidateRemote(row);
  if (remote !== null) return { kind: "register", remote };
  if (row.repo === null) return { kind: "settings", reason: "no-repo" };
  if (row.repoHost !== REMOTE_HOST) return { kind: "settings", reason: "host" };
  return { kind: "settings", reason: "repo-form" };
}

// 등록하지 않은 것의 링크로 옮긴 등록 화면 위쪽의 안내 띠 글입니다. server는 설정에 적힌 장비 이름입니다.
// 이름은 맨 앞에만 넣고 뒤의 두 곳은 "이 서버"로 적어, 이름의 끝소리에 따라 조사가 틀리지 않게 합니다.
export function registerGuideText(server: string): string {
  return `${server}에 떠 있는 것을 등록하는 길은 둘입니다. 이미 등록한 개인 프로젝트의 것이면 아래 프로젝트 표에서 그 프로젝트의 수정을 눌러 떠 있는 곳을 이 서버로 고릅니다. 아직 등록하지 않은 프로젝트면 새 프로젝트에서 이 맥에 받아 둔 폴더를 적고 구분은 개인, 떠 있는 곳은 이 서버를 고릅니다.`;
}

export function projectPath(name: string): string {
  return `/api/projects/${encodeURIComponent(name)}`;
}

export function deployedRequest(server: string): EditProjectRequest {
  return { deployed: server };
}

// 등록 요청의 본문입니다. 폴더 칸을 비우면 원격 주소로, 적으면 그 폴더로 등록합니다.
export function registerRequest(
  form: { remote: string; name: string; path: string },
  server: string,
): AddProjectRequest {
  const path = orNull(form.path);
  const name = form.name.trim();
  if (path === null) {
    return { remote: form.remote, name, scope: "personal", deployed: server };
  }
  return { path, name, scope: "personal", deployed: server };
}

// 이름 칸의 처음 값입니다. 저장소 글의 마지막 "/" 뒤입니다.
export function firstName(repo: string): string {
  return repo.slice(repo.lastIndexOf("/") + 1);
}

// 폴더로 등록한 답이 후보와 다른 저장소인지 봅니다. 답에 원격이 없거나(칸째 없음) 후보의 저장소를 모르면 다른 저장소로 봅니다.
export function otherRepository(candidate: UnregisteredDeploy, answer: ProjectView): boolean {
  if (answer.remote === undefined || candidate.repo === null) return true;
  return repoOf(answer.remote) !== candidate.repo.toLowerCase();
}
