// [Q1] 개인 서버 탭의 둘째 묶음 "등록하지 않은 것"입니다. 이름과 상태만 보이고 판정하지 않습니다.
import { useState } from "react";
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "../components/ui/table";
import { cn } from "../lib/cn";
import { repoCell, sameRepoNames, visibleUnregistered } from "../lib/deploy";
import { timeAgoAt } from "../lib/programs";
import type { DeploySection, ProjectView, UnregisteredDeploy } from "../types";
import { ContainerLine } from "./DeployedProjects";
// [Q1] 등록 칸의 단추입니다.
import { UnregisteredActions } from "./UnregisteredActions";
import {
  DIMMED,
  GROUP_TITLE,
  LINE_CLASS,
  PATH_CLASS,
  REMARK_CLASS,
  TabGroup,
} from "./programParts";

// 묶음의 설명 줄입니다. 늘 맨 위에 있습니다.
const UNREGISTERED_INTRO =
  "서버에 떠 있는데 등록한 프로젝트에 이어지지 않은 것입니다. 이름과 상태만 보이고 판정은 하지 않습니다. 등록했지만 떠 있는 곳을 적지 않은 프로젝트의 것도 여기에 보입니다.";
// 새 값에서 그릴 줄이 없고 가린 것도 가르지 못한 묶음도 없을 때의 글입니다.
const NO_UNREGISTERED_LINE = "등록하지 않은 것이 없습니다.";
// 컨테이너의 이미지 글을 읽지 못했을 때 그 자리의 글입니다.
const IMAGE_UNREAD = "이미지 글을 읽지 못함";

// 지난 값으로 그린 이 묶음의 때입니다.
function lastReadLine(readAt: string, now: Date): string {
  return `${timeAgoAt(readAt, now)} 읽은 결과입니다.`;
}

// 가린 컨테이너는 이름 없이 수만 적습니다.
function withheldLine(count: number): string {
  return `회사로 등록했거나 막힌 프로젝트와 이름·저장소·주인이 겹치는 컨테이너와 그 묶음의 컨테이너 ${count}개는 적지 않았습니다.`;
}

// 지난 값에서 그릴 줄이 없을 때의 글입니다. 지금도 없다고 말하지 않습니다.
function lastNoUnregisteredLine(readAt: string, now: Date): string {
  return `${timeAgoAt(readAt, now)} 읽었을 때는 등록하지 않은 것이 없었습니다.`;
}

// [Q1] 방금 폴더로 등록한 프로젝트가 후보와 다른 저장소라는 줄입니다. 화면 상태로만 들고 있습니다.
function otherRepositoryText(name: string): string {
  return `방금 등록한 폴더는 ${name}과 다른 저장소입니다. 등록 화면에서 그 프로젝트의 폴더를 고치거나 지우세요.`;
}

// 이름 아래의 줄입니다. compose 묶음이면 컨테이너 수를 함께 적습니다.
function bundleLine(row: UnregisteredDeploy): string {
  return row.compose ? `compose 묶음 · ${row.containers.length}개` : "컨테이너";
}

// 위에서부터 설명 줄, 지난 값의 때, 가린 글, 다른 저장소의 줄, 표, 없다는 글의 차례입니다. 판정하지 않으므로 결과도 등급 색도 없습니다.
// 다른 저장소의 줄은 마지막 하나만 화면 상태로 듭니다. 탭을 바꾸면 이 묶음이 지워지므로 줄도 사라집니다.
export function UnregisteredDeploys({
  deploy,
  readAt,
  server,
  projects,
  fresh,
  now,
  checking,
  refresh,
  reportError,
}: {
  // 떠 있는 것의 칸입니다. 다 읽은 적이 있는 칸만 받습니다.
  deploy: DeploySection;
  // 이 묶음을 읽은 때입니다. 새 값이면 지금 읽은 때, 지난 값이면 마지막으로 다 읽은 때입니다.
  readAt: string;
  // 탭의 장비 이름입니다. 이 서버에 떠 있다고 적은 같은 저장소의 후보를 가리고, 등록 칸의 단추에 넘깁니다.
  server: string;
  // 설정의 프로젝트입니다. 가리기와 같은 저장소의 이름, 등록 칸에 씁니다.
  projects: readonly ProjectView[];
  // 첫 묶음과 같은 판정입니다. 거짓이면 지난 값이라 때를 적고 줄을 흐립니다.
  fresh: boolean;
  // 읽은 때를 셀 때 씁니다.
  now: Date;
  // [Q1] 아래 셋은 등록 칸의 단추가 씁니다.
  // 점검이 도는 동안 참입니다. 등록 칸의 단추를 끕니다.
  checking: boolean;
  // 등록 칸의 단추가 보낸 뒤 보고서와 설정을 다시 읽습니다.
  refresh: () => Promise<void>;
  // 등록 칸의 단추가 받은 401을 위쪽으로 넘깁니다.
  reportError: (e: unknown) => void;
}) {
  // [Q1] 폴더로 등록한 답이 다른 저장소였던 후보의 이름입니다.
  const [otherRepo, setOtherRepo] = useState<string | null>(null);
  const rows = visibleUnregistered(deploy, projects, server);
  return (
    <TabGroup title={GROUP_TITLE.unregistered} count={rows.length > 0 ? rows.length : undefined}>
      <p className={LINE_CLASS}>{UNREGISTERED_INTRO}</p>
      {!fresh && <p className={LINE_CLASS}>{lastReadLine(readAt, now)}</p>}
      {deploy.withheld > 0 && <p className={LINE_CLASS}>{withheldLine(deploy.withheld)}</p>}
      {/* [Q1] 등록 단추가 남긴 다른 저장소의 줄입니다. */}
      {otherRepo !== null && <p className={LINE_CLASS}>{otherRepositoryText(otherRepo)}</p>}
      {rows.length > 0 && (
        <Table>
          <TableHeader>
            <TableRow>
              <TableHead>이름</TableHead>
              <TableHead>컨테이너</TableHead>
              <TableHead>저장소</TableHead>
              {/* [Q1] 등록 칸의 머리입니다. */}
              <TableHead>등록</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {rows.map((row) => {
              const cell = repoCell(row, sameRepoNames(row, projects));
              return (
                // key: 같은 이름이라도 compose 묶음과 홀로 띄운 컨테이너는 다른 줄입니다.
                <TableRow
                  key={`${row.compose ? "compose" : "lone"}:${row.name}`}
                  className={cn(!fresh && DIMMED)}
                >
                  <TableCell>
                    <span className="block max-w-[16rem] truncate font-medium" title={row.name}>
                      {row.name}
                    </span>
                    <p className={REMARK_CLASS}>{bundleLine(row)}</p>
                  </TableCell>
                  <TableCell>
                    {row.containers.map((container, index) => (
                      // key: 같은 이름의 컨테이너가 둘 와도 부딪히지 않게 차례를 붙입니다.
                      <div key={`${index}:${container.name}`}>
                        <ContainerLine container={container} source="unknown" finding={undefined} />
                        <p className={PATH_CLASS}>{container.image ?? IMAGE_UNREAD}</p>
                      </div>
                    ))}
                  </TableCell>
                  <TableCell>
                    <span>{cell.text}</span>
                    {cell.notes.map((note, index) => (
                      // key: 아래 줄은 차례가 정해져 있고 같은 글이 둘 오지 않습니다.
                      <p key={`${index}:${note}`} className={REMARK_CLASS}>
                        {note}
                      </p>
                    ))}
                  </TableCell>
                  {/* [Q1] 등록 칸입니다. */}
                  <TableCell>
                    <UnregisteredActions
                      row={row}
                      projects={projects}
                      server={server}
                      checking={checking}
                      refresh={refresh}
                      reportError={reportError}
                      onOtherRepository={setOtherRepo}
                    />
                  </TableCell>
                </TableRow>
              );
            })}
          </TableBody>
        </Table>
      )}
      {rows.length === 0 && deploy.withheld === 0 && deploy.unsorted === 0 && (
        <p className={LINE_CLASS}>
          {fresh ? NO_UNREGISTERED_LINE : lastNoUnregisteredLine(readAt, now)}
        </p>
      )}
    </TabGroup>
  );
}
