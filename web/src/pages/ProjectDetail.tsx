import type { ReactNode } from "react";
import { SeverityBadge } from "../components/SeverityBadge";
import { Button } from "../components/ui/button";
import { Dialog } from "../components/ui/dialog";
import { sortFindings, timeAgo } from "../lib/findings";
import { SKIP_REASON_LABEL } from "../lib/projects";
import type { Finding, GitSummary, ProjectSummary } from "../types";

// 프로젝트 한 개의 상세입니다. 대화상자(Dialog) 안에서 스크롤하므로 결과가 많아도 표는 한 줄씩 그대로입니다.
// Esc, 바깥 누르기, 닫기 단추로 닫습니다. 나머지는 Dialog가 맡습니다.
export function ProjectDetail({
  project,
  findings,
  now,
  onClose,
}: {
  project: ProjectSummary | null;
  findings: readonly Finding[];
  now: Date;
  onClose: () => void;
}) {
  // 열쇠(key)를 프로젝트 이름으로 줘서, 다른 프로젝트를 열면 스크롤 같은 안쪽 상태가 새로 시작합니다.
  return (
    <Dialog
      open={project !== null}
      onClose={onClose}
      size="lg"
      title={project?.name ?? ""}
      description={project ? (project.scope === "company" ? "회사" : "개인") : undefined}
      footer={<Button onClick={onClose}>닫기</Button>}
    >
      {project && (
        <div key={project.name} className="space-y-5">
          {project.skipped && (
            <p className="rounded-lg border border-border bg-muted/40 px-3 py-2 text-[13px]">
              {SKIP_REASON_LABEL[project.skipped]}
            </p>
          )}
          <FindingsSection findings={findings} />
          {/* 읽지 못한 프로젝트는 스택·git·패키지를 알 수 없어 그 구역을 보이지 않습니다. */}
          {!project.skipped && (
            <>
              <StackSection project={project} />
              <GitSection project={project} now={now} />
              <Section title="패키지">
                <p>
                  전체 {project.packages.total}개 · 비공개 {project.packages.private}개
                </p>
              </Section>
            </>
          )}
        </div>
      )}
    </Dialog>
  );
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section>
      <h3 className="mb-1.5 text-xs font-semibold text-muted-foreground">{title}</h3>
      <div className="text-[13px] break-words">{children}</div>
    </section>
  );
}

function FindingsSection({ findings }: { findings: readonly Finding[] }) {
  // 등급 높은 순으로 정렬한 새 목록을 씁니다.
  const sorted = sortFindings(findings);
  return (
    <Section title={`점검 결과 ${sorted.length}건`}>
      {sorted.length === 0 ? (
        <p className="text-muted-foreground">점검 결과가 없습니다</p>
      ) : (
        <ul className="divide-y divide-border rounded-lg border border-border">
          {sorted.map((f) => {
            return (
              <li key={f.id} data-finding={f.id} className="space-y-1 px-3 py-2">
                <div className="flex items-start gap-2">
                  <SeverityBadge severity={f.severity} />
                  <span className="min-w-0 font-medium">{f.title}</span>
                </div>
                {f.evidence.length > 0 && (
                  <ul className="space-y-0.5 pl-1 font-mono text-xs text-muted-foreground">
                    {f.evidence.map((line, index) => (
                      // key: 같은 줄이 겹칠 수 있어 순서 번호를 함께 씁니다.
                      <li key={`${index}:${line}`}>{line}</li>
                    ))}
                  </ul>
                )}
                {f.suggestion && <p className="text-muted-foreground">제안: {f.suggestion}</p>}
              </li>
            );
          })}
        </ul>
      )}
    </Section>
  );
}

// 이름 · 버전 · 근거(source)를 한 줄로 보입니다.
function SourceLine({ label, source }: { label: string; source: string }) {
  return (
    <li className="flex flex-wrap items-baseline gap-x-2">
      <span className="font-medium">{label}</span>
      <span className="font-mono text-xs text-muted-foreground">{source}</span>
    </li>
  );
}

function StackSection({ project }: { project: ProjectSummary }) {
  const { runtimes, frameworks, lockfiles } = project.stack;
  return (
    <Section title="스택">
      <dl className="grid grid-cols-[5.5rem_minmax(0,1fr)] gap-x-3 gap-y-2">
        <dt className="text-muted-foreground">런타임</dt>
        <dd>
          {runtimes.length === 0 ? (
            "—"
          ) : (
            <ul>
              {runtimes.map((r) => (
                <SourceLine
                  key={`${r.runtime}:${r.source}`}
                  label={`${r.runtime} ${r.version}`}
                  source={r.source}
                />
              ))}
            </ul>
          )}
        </dd>
        <dt className="text-muted-foreground">프레임워크</dt>
        <dd>
          {frameworks.length === 0 ? (
            "—"
          ) : (
            <ul>
              {frameworks.map((fw) => (
                <SourceLine
                  key={`${fw.name}:${fw.source}`}
                  label={`${fw.name} ${fw.version}`}
                  source={fw.source}
                />
              ))}
            </ul>
          )}
        </dd>
        <dt className="text-muted-foreground">락 파일</dt>
        <dd>
          {lockfiles.length === 0 ? (
            "—"
          ) : (
            <ul className="font-mono text-xs">
              {lockfiles.map((name) => (
                <li key={name}>{name}</li>
              ))}
            </ul>
          )}
        </dd>
      </dl>
    </Section>
  );
}

function GitSection({ project, now }: { project: ProjectSummary; now: Date }) {
  if (!project.isGit || !project.git) {
    return (
      <Section title="git">
        <p className="text-muted-foreground">git 저장소가 아닙니다</p>
      </Section>
    );
  }
  return (
    <Section title="git">
      <GitRows git={project.git} now={now} />
    </Section>
  );
}

function GitRows({ git, now }: { git: GitSummary; now: Date }) {
  return (
    <dl className="grid grid-cols-[5.5rem_minmax(0,1fr)] gap-x-3 gap-y-2">
      <dt className="text-muted-foreground">원격 주소</dt>
      <dd>
        {git.remotes.length === 0 ? (
          "원격 없음"
        ) : (
          <ul>
            {git.remotes.map((remote) => (
              <li key={remote.name} className="flex flex-wrap items-baseline gap-x-2">
                <span className="font-medium">{remote.name}</span>
                {/* 보고서에 담긴 가린 주소만 보입니다. */}
                <span className="font-mono text-xs break-all text-muted-foreground">
                  {remote.url}
                </span>
              </li>
            ))}
          </ul>
        )}
      </dd>
      <dt className="text-muted-foreground">읽은 가지</dt>
      <dd>
        {git.branch ?? "—"} {git.from === "folder" ? "(폴더 그대로)" : "(기준 가지)"}
      </dd>
      {git.from === "remoteBase" && (
        <>
          <dt className="text-muted-foreground">받아 온 때</dt>
          <dd>{git.fetchedAt ? timeAgo(git.fetchedAt, now) : "알 수 없음"}</dd>
        </>
      )}
      <dt className="text-muted-foreground">마지막 커밋</dt>
      <dd>{git.lastCommitAt ? timeAgo(git.lastCommitAt, now) : "—"}</dd>
    </dl>
  );
}
