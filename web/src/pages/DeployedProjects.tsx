// 개인 서버 탭의 첫 묶음 `떠 있는 프로젝트`의 안쪽입니다. 글과 판정은 lib/deploy.ts가 정하고 여기서는 그리기만 합니다.
// 이름, 이미지, 폴더, 가지는 서버가 보낸 글이라 React의 글 노드로만 넣고 링크로 만들지 않습니다.
import { Badge } from "../components/ui/badge";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "../components/ui/table";
import { cn } from "../lib/cn";
import {
  BASE_CHANGED,
  BLOCKED_TEXT,
  NOT_FOUND,
  NO_CONTAINERS_LINE,
  NO_ROWS_NOTE,
  PARTIAL_NOTE,
  PENDING_TEXT,
  STALE_MISMATCH_LABEL,
  UNKNOWN,
  UNMATCHED_TITLE,
  baseNote,
  commitCell,
  compareCell,
  containerText,
  containerTitle,
  dotTone,
  folderText,
  isGreenSame,
  linkText,
  missingSentence,
  noContainersAnywhere,
  placeFindings,
  staleRowNote,
  unsortedLine,
  withCarried,
  type BaseNote,
  type CommitCell,
  type CompareCell,
  type DeployRow,
  type LinkText,
  type RowFindings,
} from "../lib/deploy";
import { severityLabel, sortFindings } from "../lib/findings";
import type {
  CommitSource,
  DeployedContainer,
  DeployedFolder,
  DeploySection,
  Finding,
  ProjectSummary,
  ProjectView,
} from "../types";
import {
  DIMMED,
  DOT_COLOR,
  LINE_CLASS,
  NoteWithLink,
  PATH_CLASS,
  REMARK_CLASS,
} from "./programParts";

// 묶음의 안쪽입니다. 위에서부터 컨테이너가 없다는 줄, 줄이 없을 때의 점선 상자, 가르지 못한 묶음이 있다는 줄, 표, 줄을 찾지 못한 결과의 차례입니다.
export function DeployedProjects({
  server,
  deploy,
  rows,
  fresh,
  findings,
  reportProjects,
  configProjects,
  now,
}: {
  // 탭의 장비 이름입니다.
  server: string;
  // 표를 그리는 떠 있는 것의 칸입니다(새 값이거나 지난 값이 있는 칸).
  deploy: DeploySection;
  // deployRows의 값입니다. 묶음 제목의 수와 같은 목록입니다.
  rows: DeployRow[];
  // 표가 새 값인지입니다. 거짓이면 보고서의 줄과 가르지 못한 묶음 줄을 흐립니다.
  fresh: boolean;
  // 개인 보고서의 결과입니다. 이 서버의 deploy.*만 줄에 붙이고 나머지는 버립니다.
  findings: readonly Finding[];
  // 같은 보고서의 프로젝트 줄입니다. 받아 둔 지 오래됨과 그 뒤로 바뀐 기준 가지를 봅니다.
  reportProjects: readonly ProjectSummary[];
  // 설정의 프로젝트입니다. 못 찾은 줄의 noRemote를 봅니다.
  configProjects: readonly ProjectView[];
  // 지난 줄과 못 찾은 줄의 때, 받아 둔 날수를 셀 때 씁니다.
  now: Date;
}) {
  // 흐린 표(지난 값)에도 배지는 그대로 붙습니다. 보고서가 그 결과를 지난 것으로 남겨 두었고 탭의 수에 세기 때문입니다.
  const placed = placeFindings(findings, server, rows);
  return (
    <div className="space-y-3">
      {/* [Q1] 등록하지 않은 것의 목록(가리기 전)도 비어야 컨테이너가 없다고 씁니다. */}
      {fresh && noContainersAnywhere(deploy, rows) && (
        <p className={LINE_CLASS}>{NO_CONTAINERS_LINE}</p>
      )}
      {rows.length === 0 ? (
        <NoteWithLink text={NO_ROWS_NOTE} />
      ) : (
        <>
          {deploy.unsorted !== 0 && (
            <p className={cn(LINE_CLASS, !fresh && DIMMED)}>{unsortedLine(deploy.unsorted)}</p>
          )}
          <Table>
            <TableHeader>
              <TableRow>
                <TableHead>프로젝트</TableHead>
                <TableHead>반영된 커밋</TableHead>
                <TableHead>기준 가지와 견줌</TableHead>
                <TableHead>컨테이너</TableHead>
              </TableRow>
            </TableHeader>
            <TableBody>
              {rows.map((row, index) => (
                // key: 같은 이름의 두 줄이 와도 부딪히지 않게 차례를 붙입니다. (줄은 보고서를 읽을 때마다 통째로 바뀝니다)
                <DeployedRowView
                  key={`${index}:${rowName(row)}`}
                  row={row}
                  deploy={deploy}
                  dimmed={rowDimmed(row, fresh)}
                  // 같은 이름의 줄이 둘 와도 결과는 첫 줄에만 붙입니다. 탭의 수에 하나로 센 결과를 두 번 그리지 않습니다.
                  found={
                    rows.findIndex((other) => rowName(other) === rowName(row)) === index
                      ? placed.rows.get(rowName(row))
                      : undefined
                  }
                  reportProjects={reportProjects}
                  configProjects={configProjects}
                  now={now}
                />
              ))}
            </TableBody>
          </Table>
        </>
      )}
      <UnmatchedFindings findings={placed.unmatched} />
    </div>
  );
}

// 어느 줄에도 붙지 못한 이 서버의 deploy.* 결과입니다. 숫자에 센 것이 보이지 않는 길을 막습니다. 없으면 그리지 않습니다.
export function UnmatchedFindings({
  findings,
}: {
  // placeFindings의 unmatched입니다. 이미 sortFindings 차례입니다.
  findings: readonly Finding[];
}) {
  if (findings.length === 0) return null;
  return (
    <div>
      <h3 className="mt-3 text-xs font-medium text-muted-foreground">{UNMATCHED_TITLE}</h3>
      {findings.map((f) => (
        <ResultLine key={f.id} finding={f} withProject />
      ))}
    </div>
  );
}

// 결과 한 줄입니다: 등급 이름의 배지와 결과의 제목. 지난 결과면 제목 끝에 " (지난 결과)"가 붙습니다.
// 글은 제 span 하나에 둡니다.
function ResultLine({
  finding,
  withProject,
}: {
  // 그릴 결과입니다.
  finding: Finding;
  // 참이면 제목 앞에 "<프로젝트> · "를 붙입니다. 프로젝트가 없으면 id를 씁니다.
  withProject: boolean;
}) {
  return (
    <div className={REMARK_CLASS}>
      <Badge
        variant={finding.severity}
        title={finding.suggestion ?? undefined}
        data-finding={finding.id}
      >
        {severityLabel(finding.severity)}
      </Badge>{" "}
      <span>
        {withProject ? `${finding.project ?? finding.id} · ` : ""}
        {withCarried(finding.title, finding)}
      </span>
    </div>
  );
}

// 줄의 프로젝트 이름입니다.
function rowName(row: DeployRow): string {
  return row.kind === "linked" || row.kind === "missing" ? row.project.name : row.name;
}

// 보고서의 줄은 표가 지난 값이거나 그 줄이 지난 줄이면 흐립니다. 설정에서 온 줄은 지난 값이 아니라 흐리지 않습니다.
function rowDimmed(row: DeployRow, fresh: boolean): boolean {
  switch (row.kind) {
    case "linked":
      return !fresh || row.stale;
    case "missing":
      return !fresh;
    case "pending":
    case "blocked":
      return false;
  }
}

// 표의 한 줄입니다. 이어진 줄은 칸 넷, 그 밖은 이름 칸과 뒤 세 칸을 합친 문장입니다.
function DeployedRowView({
  row,
  deploy,
  dimmed,
  found,
  reportProjects,
  configProjects,
  now,
}: {
  // 그릴 줄입니다.
  row: DeployRow;
  // 그 줄이 든 떠 있는 것의 칸입니다. 초록과 못 찾은 줄의 문장이 unsorted를 봅니다.
  deploy: DeploySection;
  // 참이면 줄을 흐립니다.
  dimmed: boolean;
  // 이 줄에 붙은 결과입니다(placeFindings). 붙은 것이 없거나 같은 이름의 앞 줄이 있으면 undefined입니다.
  found: RowFindings | undefined;
  // 같은 보고서의 프로젝트 줄입니다.
  reportProjects: readonly ProjectSummary[];
  // 설정의 프로젝트입니다.
  configProjects: readonly ProjectView[];
  // 지금 시각입니다.
  now: Date;
}) {
  const className = cn(dimmed && DIMMED);
  const underName = found?.underName ?? [];
  if (row.kind === "pending" || row.kind === "blocked") {
    return (
      <TableRow className={className}>
        <ProjectNameCell
          name={row.name}
          link={null}
          staleNote={null}
          folders={[]}
          findings={underName}
        />
        <MergedCell text={row.kind === "pending" ? PENDING_TEXT : BLOCKED_TEXT} gone={null} />
      </TableRow>
    );
  }
  const { project } = row;
  if (row.kind === "missing") {
    const noRemote = configProjects.find((p) => p.name === project.name)?.noRemote ?? false;
    return (
      <TableRow className={className}>
        <ProjectNameCell
          name={project.name}
          link={null}
          staleNote={null}
          folders={project.folders}
          findings={underName}
        />
        <MergedCell
          text={missingSentence(project, deploy, noRemote, now)}
          gone={found?.gone ?? null}
        />
      </TableRow>
    );
  }
  const reported = reportProjects.find((p) => p.name === project.name);
  return (
    <TableRow className={className}>
      <ProjectNameCell
        name={project.name}
        link={linkText(project.linkedBy)}
        staleNote={row.stale ? staleRowNote(project, now) : null}
        folders={project.folders}
        findings={underName}
      />
      <CommitCellView cell={commitCell(project.commit)} />
      <CompareCellView
        cell={compareCell(project.compare)}
        green={isGreenSame(project, deploy)}
        note={baseNote(project.compare, reported, now)}
        mismatch={found?.mismatch ?? null}
      />
      <TableCell>
        {project.containers.length === 0
          ? UNKNOWN
          : project.containers.map((container, index) => (
              // key: 같은 이름의 컨테이너가 둘 와도 부딪히지 않게 차례를 붙입니다.
              <ContainerLine
                key={`${index}:${container.name}`}
                container={container}
                source={project.commit.source}
                // 같은 이름의 컨테이너가 둘 와도 결과는 첫 줄에만 붙입니다. 하나로 센 결과를 두 번 그리지 않습니다.
                finding={
                  project.containers.findIndex((other) => other.name === container.name) === index
                    ? found?.containers.get(container.name)
                    : undefined
                }
              />
            ))}
      </TableCell>
    </TableRow>
  );
}

// 프로젝트 칸입니다. 이름 아래로 지난 줄 글, 이은 방법 덧글, 서버 폴더 줄, 결과 줄의 차례입니다.
function ProjectNameCell({
  name,
  link,
  staleNote,
  folders,
  findings,
}: {
  // 프로젝트 이름입니다.
  name: string;
  // 이은 방법의 글입니다. 이어진 줄이 아니면 null입니다.
  link: LinkText | null;
  // 지난 줄의 글입니다. 지난 줄이 아니면 null입니다.
  staleNote: string | null;
  // 서버 폴더들입니다.
  folders: readonly DeployedFolder[];
  // 이름 아래에 그릴 이 줄의 결과입니다(RowFindings.underName). sortFindings 차례로 그립니다.
  findings: readonly Finding[];
}) {
  return (
    <TableCell>
      <span title={link?.title ?? name} className="block max-w-[16rem] truncate font-medium">
        {name}
      </span>
      {staleNote !== null && <div className={REMARK_CLASS}>{staleNote}</div>}
      {link !== null && link.note !== null && <div className={REMARK_CLASS}>{link.note}</div>}
      {folders.map((folder, index) => (
        // key: 같은 폴더 줄이 둘 와도 부딪히지 않게 차례를 붙입니다.
        <div key={`${index}:${folder.path}`} className={PATH_CLASS}>
          {folderText(folder)}
        </div>
      ))}
      {sortFindings(findings).map((f) => (
        <ResultLine key={f.id} finding={f} withProject={false} />
      ))}
    </TableCell>
  );
}

// 반영된 커밋 칸입니다.
function CommitCellView({ cell }: { cell: CommitCell }) {
  return (
    <TableCell>
      {cell.code !== null ? (
        <>
          <code title={cell.code.full}>{cell.code.short}</code>
          {` · ${cell.label}`}
        </>
      ) : (
        <span title={cell.title ?? undefined}>{cell.label}</span>
      )}
      {cell.partial && ` · ${PARTIAL_NOTE}`}
      {cell.below !== null && (
        <div className={REMARK_CLASS} title={cell.below.title}>
          {cell.below.text}
        </div>
      )}
    </TableCell>
  );
}

// 기준 가지와 견줌 칸입니다. 앞 낱말은 제 span에 두어 초록(같음)을 그 낱말에만 겁니다.
// mismatch 결과가 있으면 견준 끝이 behind·ahead·diverged일 때 앞 낱말을 그 등급의 배지로, 그 밖이면 칸 아래에 [지난 결과] 줄을 그립니다.
function CompareCellView({
  cell,
  green,
  note,
  mismatch,
}: {
  // compareCell의 값입니다.
  cell: CompareCell;
  // 참이면 앞 낱말을 초록으로 그립니다(isGreenSame).
  green: boolean;
  // 받아 둔 지 오래됨과 그 뒤로 바뀐 기준 가지입니다(baseNote).
  note: BaseNote;
  // 이 줄의 deploy.mismatch 결과입니다. 없으면 null입니다.
  mismatch: Finding | null;
}) {
  return (
    <TableCell>
      {mismatch !== null && cell.mismatchable ? (
        <Badge
          variant={mismatch.severity}
          title={mismatch.suggestion ?? undefined}
          data-finding={mismatch.id}
        >
          {withCarried(cell.head, mismatch)}
        </Badge>
      ) : (
        <span className={green ? "text-ok" : undefined}>{cell.head}</span>
      )}
      {cell.rest}
      {note.stale !== null && (
        <>
          {" · "}
          <span className="text-sev-medium">{note.stale}</span>
        </>
      )}
      {cell.below !== null && <div className={REMARK_CLASS}>{cell.below}</div>}
      {note.changed && <div className={REMARK_CLASS}>{BASE_CHANGED}</div>}
      {/* 지난 결과의 줄은 그 자체가 지난 결과라 " (지난 결과)"를 겹쳐 적지 않습니다. */}
      {mismatch !== null && !cell.mismatchable && (
        <div className={REMARK_CLASS}>
          <Badge
            variant={mismatch.severity}
            title={mismatch.suggestion ?? undefined}
            data-finding={mismatch.id}
          >
            {STALE_MISMATCH_LABEL}
          </Badge>{" "}
          <span>{mismatch.title}</span>
        </div>
      )}
    </TableCell>
  );
}

// 못 찾은 줄과 설정에만 있는 줄의 뒤 세 칸을 합친 문장입니다. 문장은 제 span 하나에 둡니다. 줄 바꿈 class는 칸의 whitespace-nowrap을 className으로 덮을 수 없어 span에 둡니다.
// deploy.gone 결과가 있으면 문장 앞에 그 등급의 배지 "찾지 못함"을 둡니다.
function MergedCell({
  text,
  gone,
}: {
  // 합친 칸의 문장입니다.
  text: string;
  // 이 줄의 deploy.gone 결과입니다. 없으면 null입니다.
  gone: Finding | null;
}) {
  return (
    <TableCell colSpan={3}>
      {gone !== null && (
        <>
          <Badge
            variant={gone.severity}
            title={gone.suggestion ?? undefined}
            data-finding={gone.id}
          >
            {withCarried(NOT_FOUND, gone)}
          </Badge>{" "}
        </>
      )}
      <span className="whitespace-normal break-keep text-muted-foreground">{text}</span>
    </TableCell>
  );
}

// 컨테이너 한 줄입니다: 점, 이름(title은 이미지와 서비스), 상태 글. 점은 aria-hidden이고 옆의 글이 같은 뜻을 말합니다.
// 이미지 글은 이름의 title로만 보입니다. 그 컨테이너의 결과가 있으면 점은 그 등급의 색이고 상태 글 전체가 그 등급의 배지입니다.
export function ContainerLine({
  container,
  source,
  finding,
}: {
  // 컨테이너 한 줄입니다.
  container: DeployedContainer;
  // 그 줄의 커밋 근원입니다. mixed일 때만 줄 끝에 커밋 조각이 붙습니다.
  source: CommitSource;
  // 이 컨테이너의 deploy.container 결과입니다. 둘째 묶음은 늘 undefined를 넘깁니다.
  finding: Finding | undefined;
}) {
  return (
    <div>
      <span aria-hidden="true" className={DOT_COLOR[dotTone(container, finding)]}>
        ●
      </span>{" "}
      <span
        title={containerTitle(container) ?? container.name}
        className="inline-block max-w-[16rem] truncate align-bottom"
      >
        {container.name}
      </span>{" "}
      {finding !== undefined ? (
        <Badge
          variant={finding.severity}
          title={finding.suggestion ?? undefined}
          data-finding={finding.id}
        >
          {withCarried(containerText(container, source), finding)}
        </Badge>
      ) : (
        <span>{containerText(container, source)}</span>
      )}
    </div>
  );
}
