// 프로젝트 줄마다 반영된 커밋을 고릅니다. 차례는 이미지의 커밋 라벨, 커밋 꼴의 꼬리표, 쓸 수 있는 서버 폴더의 끝 커밋입니다.

use crate::deploy::link::LinkedProject;
use crate::deploy::{Ident, ident, record_of, stack_key};
use crate::reach::deploy::{ContainerRead, DeployRead, RepoRead, RepoState, SeenRemote};
use crate::repo_key::{commit_like, commit_matches, image_parts, parse_key, tag_commit};
use crate::repo_ref::RepoRef;
use crate::report::{CommitSource, LinkedBy};

// 반영된 커밋을 고른 끝입니다.
#[derive(Debug, PartialEq)]
pub struct Commit {
    // 소문자 16진이고 읽은 길이 그대로입니다. 근원이 mixed나 unknown이면 None입니다.
    pub value: Option<String>,
    pub source: CommitSource,
    // 컨테이너가 말한 값으로 정했으나 이어진 것을 다 보지 못했습니다.
    pub partial: bool,
    // 폴더를 읽을 차례였으나 이번에 읽지 못했습니다. 보고서에 적지 않습니다.
    pub folder_unread: bool,
    // 커밋을 말한 컨테이너의 자리 번호(읽은 답의 containers 안)와 그 값입니다.
    pub said: Vec<(usize, String)>,
}

// 프로젝트 줄 하나의 반영된 커밋을 고릅니다. 직접 이어진 컨테이너만 보고 곁 컨테이너는 보지 않습니다.
// project_ref는 그 프로젝트의 원격에서 읽은 저장소이고, 원격 없이 등록했으면 None입니다.
// 말한 컨테이너가 없으면 줄의 폴더(직접 이어진 것과 곁 컨테이너의 폴더)를 읽습니다. 곁 컨테이너만의 폴더는
// 읽지 못했음을 더할 수만 있고 쓸 수 있는 끝 커밋은 내지 않습니다(이 저장소의 원격을 단 폴더였다면 그 컨테이너는 직접 이어졌습니다).
pub fn pick_commit(
    project_ref: Option<&RepoRef>,
    linked: &LinkedProject,
    read: &DeployRead,
) -> Commit {
    // 컨테이너마다의 답입니다. 줄의 컨테이너가 자리 번호의 오름차순이라 said도 그 차례입니다.
    let mut said: Vec<(usize, String)> = Vec::new();
    let mut by_label = false;
    for row in linked.containers.iter().filter(|row| row.by.is_some()) {
        let c = &read.containers[row.index];
        if let Some((source, value)) = container_says(project_ref, c, &ident(c, read)) {
            by_label |= source == CommitSource::ImageLabel;
            said.push((row.index, value));
        }
    }

    // 모으기 1번: 가장 긴 값을 L로 두고 모든 값이 L의 앞부분이면 L입니다.
    let Some(longest) = said
        .iter()
        .map(|(_, value)| value.clone())
        .max_by_key(String::len)
    else {
        // 말한 컨테이너가 없으면 줄의 폴더에서 읽습니다(모으기 2번).
        return from_folders(project_ref, linked, read);
    };
    let (value, source) = if !said
        .iter()
        .all(|(_, value)| commit_matches(value, &longest))
    {
        (None, CommitSource::Mixed)
    } else if by_label {
        (Some(longest), CommitSource::ImageLabel)
    } else {
        (Some(longest), CommitSource::ImageTag)
    };
    // 모으기 3번은 값을 컨테이너에서 정했을 때만 봅니다(mixed는 값이 없습니다).
    let partial = value.is_some() && partly_seen(project_ref, linked, read, &said);
    Commit {
        value,
        source,
        partial,
        folder_unread: false,
        said,
    }
}

// 컨테이너 하나가 말하는 커밋입니다. 이미지 이름이 다른 저장소로 읽히면 말하지 않고(이미지 조건),
// 커밋 라벨(①)이 꼬리표(②)보다 앞섭니다. 근원은 image-label이나 image-tag뿐입니다.
fn container_says(
    project_ref: Option<&RepoRef>,
    c: &ContainerRead,
    id: &Ident,
) -> Option<(CommitSource, String)> {
    if id
        .img
        .as_ref()
        .is_some_and(|img| !same_repo(project_ref, img))
    {
        return None;
    }
    let source_is_ours = id
        .src
        .as_ref()
        .is_some_and(|key| same_repo(project_ref, &key.repo));
    // 라벨은 읽는 쪽이 이미 거른 값이지만 글자 규칙으로 한 번 더 거릅니다.
    if source_is_ours && let Some(value) = c.revision.as_deref().and_then(commit_like) {
        return Some((CommitSource::ImageLabel, value));
    }
    // 이미지 이름이 저장소로 읽히지 않으면, 소스 라벨이 없거나(None뿐) 이 저장소일 때만 꼬리표를 믿습니다.
    // 줄이지 못한 라벨(Unreadable)은 다른 저장소일 수 있어 말하지 않습니다.
    if id.img.is_none() && !matches!(c.source, SeenRemote::None) && !source_is_ours {
        return None;
    }
    let tag = image_parts(c.image.as_deref()?)?.tag?;
    Some((CommitSource::ImageTag, tag_commit(tag)?))
}

// 프로젝트의 저장소와 같은가입니다. 원격 없이 등록한 프로젝트(None)는 어떤 저장소와도 같지 않습니다.
fn same_repo(project_ref: Option<&RepoRef>, repo: &RepoRef) -> bool {
    project_ref == Some(repo)
}

// 쓸 수 있는 폴더입니다. 기록을 읽었고 끝 커밋이 있으며, 원격 있는 프로젝트는 폴더의 원격이 같은 저장소의 열쇠일 때
// (저장소의 아래 폴더인지는 보지 않습니다), 원격 없는 프로젝트는 폴더에도 원격이 없고 저장소의 맨 위 폴더일 때만입니다.
pub fn folder_usable(project_ref: Option<&RepoRef>, repo: &RepoRead) -> bool {
    if repo.state != RepoState::Read || repo.head.is_none() {
        return false;
    }
    match (&repo.remote, project_ref) {
        (SeenRemote::Key(text), Some(_)) => {
            parse_key(text).is_some_and(|key| same_repo(project_ref, &key.repo))
        }
        (SeenRemote::None, None) => !repo.sub,
        _ => false,
    }
}

// 줄의 폴더 가운데 이번에 읽지 못한 것(끝이 뚜렷하지 않은 폴더)의 경로입니다. 서버의 절대 경로이고 줄의 폴더 차례입니다.
// 폴더 기록이 오지 않은 폴더는 쓸 수 없는 폴더일 뿐 여기에 넣지 않습니다.
pub fn unread_folders<'a>(linked: &'a LinkedProject, read: &DeployRead) -> Vec<&'a str> {
    linked
        .folders
        .iter()
        .filter(|path| record_of(path, read).is_some_and(|repo| !repo.state.definite()))
        .map(String::as_str)
        .collect()
}

// 모으기 2번: 말한 컨테이너가 없을 때 줄의 폴더에서 읽습니다. 읽지 못한 폴더가 하나라도 있으면
// 쓸 수 있는 다른 폴더가 있어도 알 수 없음이고, 견주기가 까닭을 가르도록 folder_unread를 참으로 둡니다.
fn from_folders(
    project_ref: Option<&RepoRef>,
    linked: &LinkedProject,
    read: &DeployRead,
) -> Commit {
    let folder_unread = !unread_folders(linked, read).is_empty();
    let heads: Vec<&str> = if folder_unread {
        Vec::new()
    } else {
        linked
            .folders
            .iter()
            .filter_map(|path| record_of(path, read))
            .filter(|repo| folder_usable(project_ref, repo))
            .filter_map(|repo| repo.head.as_deref())
            .collect()
    };
    let (value, source) = match heads.split_first() {
        None => (None, CommitSource::Unknown),
        Some((first, rest)) if rest.iter().all(|head| head == first) => {
            (Some(first.to_string()), CommitSource::ServerFolder)
        }
        Some(_) => (None, CommitSource::Mixed),
    };
    Commit {
        value,
        source,
        partial: false,
        folder_unread,
        said: Vec::new(),
    }
}

// 모으기 3번: 컨테이너가 말한 값으로 정했으나 이어진 것을 다 보지 못했는가입니다. (가)~(라) 가운데 하나면 참입니다.
// 말한 컨테이너가 있는 묶음 안에서는 폴더의 원격과 이름으로 이어진 컨테이너의 침묵을 세지 않습니다(곁 컨테이너와 가를 수 없습니다).
fn partly_seen(
    project_ref: Option<&RepoRef>,
    linked: &LinkedProject,
    read: &DeployRead,
    said: &[(usize, String)],
) -> bool {
    let spoke = |index: usize| said.iter().any(|(at, _)| *at == index);
    // 직접 이어진 컨테이너입니다. 곁 컨테이너(by가 None)는 보지 않습니다.
    let direct: Vec<_> = linked
        .containers
        .iter()
        .filter(|row| row.by.is_some())
        .collect();

    // (가) 소스 라벨이나 이미지 이름으로 직접 이어졌는데 말하지 않은 것이 있습니다.
    let identity_silent = direct.iter().any(|row| {
        matches!(row.by, Some(LinkedBy::SourceLabel | LinkedBy::ImageName)) && !spoke(row.index)
    });
    // (나) 소스 라벨로만 닿은 컨테이너(이미지 이름이 없고 폴더도 이 저장소가 아님)가 말했고,
    // 직접 이어진 것 가운데(무엇으로 이어졌든) 말하지 않은 것이 있습니다. 같은 저장소는 same_repo로만 봅니다.
    let label_only = said.iter().any(|(index, _)| {
        let c = &read.containers[*index];
        let id = ident(c, read);
        id.img.is_none()
            && id
                .src
                .as_ref()
                .is_some_and(|key| same_repo(project_ref, &key.repo))
            && !id
                .dir
                .as_ref()
                .is_some_and(|key| same_repo(project_ref, &key.repo))
    });
    let any_silent = direct.iter().any(|row| !spoke(row.index));
    // (라) 직접 이어진 컨테이너가 있는 묶음 가운데, 그 묶음의 직접 이어진 것이 아무도 말하지 않은 묶음이 있습니다.
    let silent_stack = direct.iter().any(|row| {
        let stack = stack_key(read, row.index);
        !direct
            .iter()
            .any(|other| stack_key(read, other.index) == stack && spoke(other.index))
    });

    // (다)는 잇기가 정한 표시를 읽기만 합니다.
    identity_silent || (label_only && any_silent) || linked.caught_on_image || silent_stack
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ProjectConfig;
    use crate::deploy::link::link;
    use crate::deploy::testkit::{answer, caught_by_name, ctr, folder, key, project};
    use crate::repo_ref::parse_remote;

    const BLOG_REMOTE: &str = "https://github.com/demo/demo-blog.git";
    const BLOG_KEY: &str = "github.com demo/demo-blog";
    const OTHER_KEY: &str = "github.com demo/demo-base";

    fn blog() -> ProjectConfig {
        project("demo-blog", Some(BLOG_REMOTE))
    }

    // 프로젝트 하나를 link로 이은 줄입니다. 걸린 컨테이너는 이름으로 고릅니다(빈 목록이면 걸린 것 없음).
    fn row_for(config: &ProjectConfig, read: &DeployRead, caught: &[&str]) -> LinkedProject {
        link(&[config], read, &caught_by_name(read, caught))
            .projects
            .remove(0)
    }

    // 그 줄에서 커밋을 고릅니다. 프로젝트의 저장소는 원격에서 읽습니다.
    fn pick(config: &ProjectConfig, read: &DeployRead, caught: &[&str]) -> Commit {
        let project_ref = config.remote.as_deref().and_then(parse_remote);
        pick_commit(project_ref.as_ref(), &row_for(config, read, caught), read)
    }

    // 컨테이너가 말한 값으로 정한 끝입니다. partial과 folder_unread는 거짓입니다.
    fn spoken(value: &str, source: CommitSource, said: &[(usize, &str)]) -> Commit {
        Commit {
            value: Some(value.to_string()),
            source,
            partial: false,
            folder_unread: false,
            said: said
                .iter()
                .map(|&(index, value)| (index, value.to_string()))
                .collect(),
        }
    }

    // 아무도 말하지 않았고 읽을 폴더도 없는 끝입니다.
    fn unknown() -> Commit {
        Commit {
            value: None,
            source: CommitSource::Unknown,
            partial: false,
            folder_unread: false,
            said: Vec::new(),
        }
    }

    // 말한 컨테이너가 없어 쓸 수 있는 폴더의 끝 커밋으로 정한 끝입니다.
    fn folder_commit(value: &str) -> Commit {
        spoken(value, CommitSource::ServerFolder, &[])
    }

    // 폴더를 읽을 차례였으나 이번에 읽지 못한 끝입니다.
    fn unread() -> Commit {
        Commit {
            folder_unread: true,
            ..unknown()
        }
    }

    // 컨테이너가 말한 값으로 정했으나 이어진 것을 다 보지 못한 끝입니다.
    fn partly(value: &str, source: CommitSource, said: &[(usize, &str)]) -> Commit {
        Commit {
            partial: true,
            ..spoken(value, source, said)
        }
    }

    #[test]
    fn label_counts_only_with_a_matching_source() {
        let a40 = "a".repeat(40);
        let a40 = a40.as_str();
        for image in ["demo-blog-web:latest", "ghcr.io/demo/demo-blog:1.4"] {
            let read = answer(
                vec![
                    ctr("demo-blog-web-1")
                        .with_source(key(BLOG_KEY))
                        .with_revision(a40)
                        .with_image(image),
                ],
                vec![],
            );
            let commit = pick(&blog(), &read, &[]);
            assert_eq!(commit, spoken(a40, CommitSource::ImageLabel, &[(0, a40)]));
        }
        let foreign = answer(
            vec![
                ctr("demo-blog-web-1")
                    .with_source(key(OTHER_KEY))
                    .with_revision(a40)
                    .with_image("ghcr.io/demo/demo-blog:1.4"),
            ],
            vec![],
        );
        assert_eq!(pick(&blog(), &foreign, &[]), unknown());
        let row = row_for(&blog(), &foreign, &[]);
        assert_eq!(row.linked_by, Some(LinkedBy::ImageName));
    }

    #[test]
    fn the_label_wins_over_the_tag_of_the_same_container() {
        let a40 = "a".repeat(40);
        let a40 = a40.as_str();
        for image in [
            "ghcr.io/demo/demo-blog:sha-bbbbbbb",
            "ghcr.io/demo/demo-blog:sha-aaaaaaa",
        ] {
            let read = answer(
                vec![
                    ctr("demo-blog-web-1")
                        .with_source(key(BLOG_KEY))
                        .with_revision(a40)
                        .with_image(image),
                ],
                vec![],
            );
            assert_eq!(
                pick(&blog(), &read, &[]),
                spoken(a40, CommitSource::ImageLabel, &[(0, a40)])
            );
        }
    }

    #[test]
    fn a_label_is_silent_when_the_image_belongs_to_another_repository() {
        let a40 = "a".repeat(40);
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .with_source(key(BLOG_KEY))
                    .with_revision(&a40)
                    .with_image("ghcr.io/demo/demo-other:sha-bbbbbbb"),
            ],
            vec![],
        );
        assert_eq!(pick(&blog(), &read, &[]), unknown());
        assert_eq!(
            row_for(&blog(), &read, &[]).linked_by,
            Some(LinkedBy::SourceLabel)
        );
    }

    #[test]
    fn without_a_usable_label_the_tag_is_read() {
        let a40 = "a".repeat(40);
        let a40 = a40.as_str();
        for (source, label) in [
            (key(OTHER_KEY), a40),
            (SeenRemote::None, a40),
            (key(BLOG_KEY), "1234567"),
            (key(BLOG_KEY), "v1.2.3"),
        ] {
            let read = answer(
                vec![
                    ctr("demo-blog-web-1")
                        .with_source(source)
                        .with_revision(label)
                        .with_image("ghcr.io/demo/demo-blog:sha-bbbbbbb"),
                ],
                vec![],
            );
            assert_eq!(
                pick(&blog(), &read, &[]),
                spoken("bbbbbbb", CommitSource::ImageTag, &[(0, "bbbbbbb")])
            );
        }
    }

    #[test]
    fn a_sha_tag_on_the_projects_image_is_the_commit() {
        let read = answer(
            vec![ctr("demo-blog-web-1").with_image("ghcr.io/demo/demo-blog:sha-81c07de")],
            vec![],
        );
        assert_eq!(
            pick(&blog(), &read, &[]),
            spoken("81c07de", CommitSource::ImageTag, &[(0, "81c07de")])
        );
    }

    #[test]
    fn a_tag_counts_on_another_registry_without_a_source_label() {
        let by_folder = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_image("registry.example.com/demo-blog:81c07de")
                    .in_dir("/srv/demo-blog"),
            ],
            vec![folder("/srv/demo-blog").with_remote(key(BLOG_KEY))],
        );
        let by_name = answer(
            vec![ctr("demo-blog").with_image("registry.example.com/demo-blog:81c07de")],
            vec![],
        );
        for (read, by) in [
            (by_folder, LinkedBy::FolderRemote),
            (by_name, LinkedBy::ContainerName),
        ] {
            assert_eq!(
                pick(&blog(), &read, &[]),
                spoken("81c07de", CommitSource::ImageTag, &[(0, "81c07de")])
            );
            assert_eq!(row_for(&blog(), &read, &[]).linked_by, Some(by));
        }
    }

    #[test]
    fn tag_is_ignored_when_the_image_belongs_to_another_repository() {
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/demo/demo-other:sha-81c07de")
                    .in_dir("/srv/demo-blog"),
            ],
            vec![folder("/srv/demo-blog").with_remote(key(BLOG_KEY))],
        );
        assert_eq!(pick(&blog(), &read, &[]), unknown());
        assert_eq!(
            row_for(&blog(), &read, &[]).linked_by,
            Some(LinkedBy::FolderRemote)
        );
    }

    #[test]
    fn a_tag_is_silent_when_the_source_label_is_foreign_or_unreadable() {
        for source in [key(OTHER_KEY), SeenRemote::Unreadable] {
            let read = answer(
                vec![
                    ctr("demo-blog")
                        .with_source(source)
                        .with_image("registry.example.com/demo-blog:81c07de"),
                ],
                vec![],
            );
            assert_eq!(pick(&blog(), &read, &[]), unknown());
            assert_eq!(
                row_for(&blog(), &read, &[]).linked_by,
                Some(LinkedBy::ContainerName)
            );
        }
    }

    #[test]
    fn side_containers_never_speak() {
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/demo/demo-blog:sha-aaaaaaa"),
                ctr("demo-blog-cache-1")
                    .in_stack("demo-blog-live")
                    .with_image("registry.example.com/demo-cache:sha-bbbbbbb"),
            ],
            vec![],
        );
        assert_eq!(
            pick(&blog(), &read, &[]),
            spoken("aaaaaaa", CommitSource::ImageTag, &[(0, "aaaaaaa")])
        );
        assert_eq!(row_for(&blog(), &read, &[]).containers.len(), 2);
    }

    #[test]
    fn a_short_value_that_prefixes_the_long_one_agrees() {
        let a40 = "a".repeat(40);
        let a40 = a40.as_str();
        let label_long = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_source(key(BLOG_KEY))
                    .with_revision(a40)
                    .with_image("demo-blog-web:latest"),
                ctr("demo-blog-worker-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/demo/demo-blog:sha-aaaaaaa"),
            ],
            vec![],
        );
        assert_eq!(
            pick(&blog(), &label_long, &[]),
            spoken(a40, CommitSource::ImageLabel, &[(0, a40), (1, "aaaaaaa")])
        );
        let tag_long = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_source(key(BLOG_KEY))
                    .with_revision("aaaaaaa")
                    .with_image("demo-blog-web:latest"),
                ctr("demo-blog-worker-1")
                    .in_stack("demo-blog-live")
                    .with_image(&format!("ghcr.io/demo/demo-blog:sha-{a40}")),
            ],
            vec![],
        );
        // 꼬리표가 긴 쪽이어도 라벨이 하나라도 있으면 근원은 image-label입니다.
        assert_eq!(
            pick(&blog(), &tag_long, &[]),
            spoken(a40, CommitSource::ImageLabel, &[(0, "aaaaaaa"), (1, a40)])
        );
    }

    #[test]
    fn containers_that_disagree_make_the_commit_mixed() {
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/demo/demo-blog:sha-aaaaaaa"),
                ctr("demo-blog-worker-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/demo/demo-blog:sha-bbbbbbb"),
                ctr("demo-blog-cache-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/demo/demo-blog:latest"),
            ],
            vec![],
        );
        // 값은 없고 컨테이너마다의 값은 남습니다.
        assert_eq!(
            pick(&blog(), &read, &[]),
            Commit {
                value: None,
                source: CommitSource::Mixed,
                partial: false,
                folder_unread: false,
                said: vec![(0, "aaaaaaa".to_string()), (1, "bbbbbbb".to_string())],
            }
        );
    }

    #[test]
    fn an_unlinked_project_has_no_commit() {
        let tools = answer(
            vec![ctr("demo-tools").with_image("ghcr.io/demo/demo-tools:sha-aaaaaaa")],
            vec![],
        );
        assert_eq!(pick(&blog(), &tools, &[]), unknown());
        assert_eq!(pick(&blog(), &answer(vec![], vec![]), &[]), unknown());
        // 이어지기만 하면 말하는 자료입니다.
        let demo_tools = project("demo-tools", Some("https://github.com/demo/demo-tools.git"));
        assert_eq!(
            pick(&demo_tools, &tools, &[]),
            spoken("aaaaaaa", CommitSource::ImageTag, &[(0, "aaaaaaa")])
        );
    }

    #[test]
    fn a_remoteless_project_reads_a_tag_only_without_a_source_label() {
        let remoteless = project("demo-blog", None);
        let read_with = |source: SeenRemote, image: &str| {
            answer(
                vec![ctr("demo-blog").with_source(source).with_image(image)],
                vec![],
            )
        };
        let plain = read_with(SeenRemote::None, "demo-blog:81c07de");
        let unreadable = read_with(SeenRemote::Unreadable, "demo-blog:81c07de");
        let foreign = read_with(key(OTHER_KEY), "demo-blog:81c07de");
        let on_ghcr = read_with(SeenRemote::None, "ghcr.io/demo/demo-blog:sha-81c07de");
        assert_eq!(
            pick(&remoteless, &plain, &[]),
            spoken("81c07de", CommitSource::ImageTag, &[(0, "81c07de")])
        );
        // 줄이지 못한 라벨과 다른 저장소의 라벨은 원격 없는 프로젝트와 같지 않고,
        // ghcr.io 이미지는 원격 없는 프로젝트에서 늘 이미지 조건에 걸립니다.
        for read in [&unreadable, &foreign, &on_ghcr] {
            assert_eq!(pick(&remoteless, read, &[]), unknown());
        }
        for read in [&plain, &unreadable, &foreign, &on_ghcr] {
            assert_eq!(
                row_for(&remoteless, read, &[]).linked_by,
                Some(LinkedBy::ContainerName)
            );
        }
    }

    #[test]
    fn folder_is_usable_only_for_the_same_repository() {
        let a40 = "a".repeat(40);
        let a40 = a40.as_str();
        for remote in [key(OTHER_KEY), SeenRemote::Unreadable, SeenRemote::None] {
            let read = answer(
                vec![
                    ctr("demo-blog-web-1")
                        .in_stack("demo-blog-live")
                        .with_image("ghcr.io/demo/demo-blog:latest")
                        .in_dir("/srv/demo-blog"),
                ],
                vec![folder("/srv/demo-blog").with_head(a40).with_remote(remote)],
            );
            assert_eq!(pick(&blog(), &read, &[]), unknown());
            let row = row_for(&blog(), &read, &[]);
            assert_eq!(row.linked_by, Some(LinkedBy::ImageName));
            assert_eq!(row.folders, vec!["/srv/demo-blog".to_string()]);
        }
    }

    #[test]
    fn no_folder_or_no_commit_is_unknown() {
        let web = || {
            ctr("demo-blog-web-1")
                .in_stack("demo-blog-live")
                .with_image("ghcr.io/demo/demo-blog:latest")
        };
        let reads = [
            answer(vec![web()], vec![]),
            answer(
                vec![web().in_dir("/srv/demo-blog")],
                vec![folder("/srv/demo-blog").ended(RepoState::NotRepo)],
            ),
            answer(
                vec![web().in_dir("/srv/demo-blog")],
                vec![folder("/srv/demo-blog").ended(RepoState::NoDir)],
            ),
            answer(
                vec![web().in_dir("/srv/demo-blog")],
                vec![folder("/srv/demo-blog").with_remote(key(BLOG_KEY))],
            ),
        ];
        for read in &reads {
            assert_eq!(pick(&blog(), read, &[]), unknown());
            assert_eq!(
                row_for(&blog(), read, &[]).linked_by,
                Some(LinkedBy::ImageName)
            );
        }
    }

    #[test]
    fn an_unread_folder_does_not_matter_when_an_image_speaks() {
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/demo/demo-blog:sha-aaaaaaa")
                    .in_dir("/srv/demo-blog"),
            ],
            vec![
                folder("/srv/demo-blog")
                    .with_remote(SeenRemote::Unreadable)
                    .ended(RepoState::Timeout),
            ],
        );
        assert_eq!(
            pick(&blog(), &read, &[]),
            spoken("aaaaaaa", CommitSource::ImageTag, &[(0, "aaaaaaa")])
        );
    }

    #[test]
    fn folder_head_is_the_last_source() {
        let a40 = "a".repeat(40);
        let a40 = a40.as_str();
        let blog_ref = parse_remote(BLOG_REMOTE);
        let top = folder("/srv/demo-blog")
            .with_remote(key(BLOG_KEY))
            .with_head(a40);
        for record in [top.clone(), top.under_parent()] {
            assert!(folder_usable(blog_ref.as_ref(), &record));
            let read = answer(
                vec![
                    ctr("demo-blog-web-1")
                        .in_stack("demo-blog-live")
                        .with_image("demo-blog-web:latest")
                        .in_dir("/srv/demo-blog"),
                ],
                vec![record],
            );
            assert_eq!(pick(&blog(), &read, &[]), folder_commit(a40));
        }
    }

    #[test]
    fn two_folder_heads_that_differ_are_mixed() {
        let a40 = "a".repeat(40);
        let a40 = a40.as_str();
        let b40 = "b".repeat(40);
        let b40 = b40.as_str();
        let read_with = |staging_head: &str| {
            answer(
                vec![
                    ctr("demo-blog-web-1")
                        .in_stack("demo-blog-live")
                        .with_image("demo-blog-web:latest")
                        .in_dir("/srv/demo-blog"),
                    ctr("demo-blog-staging-web-1")
                        .in_stack("demo-blog-staging")
                        .with_image("demo-blog-web:latest")
                        .in_dir("/srv/demo-blog-staging"),
                ],
                vec![
                    folder("/srv/demo-blog")
                        .with_remote(key(BLOG_KEY))
                        .with_head(a40),
                    folder("/srv/demo-blog-staging")
                        .with_remote(key(BLOG_KEY))
                        .with_head(staging_head),
                ],
            )
        };
        assert_eq!(
            pick(&blog(), &read_with(b40), &[]),
            Commit {
                value: None,
                source: CommitSource::Mixed,
                partial: false,
                folder_unread: false,
                said: vec![],
            }
        );
        // 폴더 둘의 끝이 같으면 그 값입니다.
        assert_eq!(pick(&blog(), &read_with(a40), &[]), folder_commit(a40));
    }

    #[test]
    fn a_remoteless_project_reads_only_a_top_folder_without_a_remote() {
        let a40 = "a".repeat(40);
        let a40 = a40.as_str();
        let remoteless = project("demo-blog", None);
        let top = folder("/srv/demo-blog").with_head(a40);
        for (record, usable, expected) in [
            (top.clone(), true, folder_commit(a40)),
            (top.clone().under_parent(), false, unknown()),
            (top.with_remote(key(BLOG_KEY)), false, unknown()),
        ] {
            assert_eq!(folder_usable(None, &record), usable);
            let read = answer(
                vec![
                    ctr("demo-blog-web-1")
                        .in_stack("demo-blog")
                        .with_image("demo-blog-web:latest")
                        .in_dir("/srv/demo-blog"),
                ],
                vec![record],
            );
            assert_eq!(pick(&remoteless, &read, &[]), expected);
        }
    }

    #[test]
    fn an_unread_folder_is_unknown_and_marked() {
        for state in [
            RepoState::NoGit,
            RepoState::Unsafe,
            RepoState::Failed,
            RepoState::Timeout,
            RepoState::Skipped,
        ] {
            let read = answer(
                vec![
                    ctr("demo-blog-web-1")
                        .in_stack("demo-blog-live")
                        .with_image("ghcr.io/demo/demo-blog:latest")
                        .in_dir("/srv/demo-blog"),
                ],
                vec![
                    folder("/srv/demo-blog")
                        .with_remote(SeenRemote::Unreadable)
                        .ended(state),
                ],
            );
            assert_eq!(pick(&blog(), &read, &[]), unread());
        }
    }

    #[test]
    fn an_unread_folder_beats_a_usable_one() {
        let a40 = "a".repeat(40);
        let a40 = a40.as_str();
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/demo/demo-blog:latest")
                    .in_dir("/srv/demo-blog"),
                ctr("demo-blog-staging-web-1")
                    .in_stack("demo-blog-staging")
                    .with_image("ghcr.io/demo/demo-blog:latest")
                    .in_dir("/srv/demo-blog-staging"),
            ],
            vec![
                folder("/srv/demo-blog")
                    .with_remote(key(BLOG_KEY))
                    .with_head(a40),
                folder("/srv/demo-blog-staging")
                    .with_remote(SeenRemote::Unreadable)
                    .ended(RepoState::Timeout),
            ],
        );
        // 쓸 수 있는 폴더가 있어도 읽지 못한 폴더가 있으면 알 수 없음입니다.
        assert_eq!(pick(&blog(), &read, &[]), unread());
    }

    #[test]
    fn unread_folders_lists_the_indefinite_folders_of_the_row() {
        let a40 = "a".repeat(40);
        let a40 = a40.as_str();
        let side = |n: u32, path: &str| {
            ctr(&format!("demo-blog-side{n}-1"))
                .in_stack("demo-blog-live")
                .with_image("demo-cache:1")
                .in_dir(path)
        };
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/demo/demo-blog:latest")
                    .in_dir("/srv/demo-blog"),
                side(1, "/srv/demo-blog-a"),
                side(2, "/srv/demo-blog-b"),
                side(3, "/srv/demo-blog-c"),
                side(4, "/srv/demo-blog-d"),
                ctr("demo-tools").in_dir("/srv/demo-tools"),
            ],
            vec![
                folder("/srv/demo-blog")
                    .with_remote(key(BLOG_KEY))
                    .with_head(a40),
                folder("/srv/demo-blog-a")
                    .with_remote(SeenRemote::Unreadable)
                    .ended(RepoState::Timeout),
                folder("/srv/demo-blog-b").ended(RepoState::NotRepo),
                folder("/srv/demo-blog-d")
                    .with_remote(SeenRemote::Unreadable)
                    .ended(RepoState::Unsafe),
                folder("/srv/demo-tools")
                    .with_remote(SeenRemote::Unreadable)
                    .ended(RepoState::Timeout),
            ],
        );
        let row = row_for(&blog(), &read, &[]);
        assert_eq!(
            unread_folders(&row, &read),
            vec!["/srv/demo-blog-a", "/srv/demo-blog-d"]
        );
        // 곁 컨테이너의 폴더도 줄에 듭니다. 뚜렷한 끝, 기록이 오지 않은 폴더, 줄에 없는 폴더는 목록에 없습니다.
        assert_eq!(row.folders.len(), 5);
    }

    #[test]
    fn partial_02_a_silent_db_beside_ghcr_speakers_is_not_partial() {
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/demo/demo-blog:sha-aaaaaaa")
                    .in_dir("/srv/demo-blog"),
                ctr("demo-blog-worker-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/demo/demo-blog:sha-aaaaaaa")
                    .in_dir("/srv/demo-blog"),
                ctr("demo-blog-db-1")
                    .in_stack("demo-blog-live")
                    .with_image("postgres:16")
                    .in_dir("/srv/demo-blog"),
            ],
            vec![folder("/srv/demo-blog").with_remote(key(BLOG_KEY))],
        );
        assert_eq!(
            pick(&blog(), &read, &[]),
            spoken(
                "aaaaaaa",
                CommitSource::ImageTag,
                &[(0, "aaaaaaa"), (1, "aaaaaaa")]
            )
        );
        // DB는 폴더의 원격으로 직접 이어졌으나 그 침묵은 세지 않습니다.
        let row = row_for(&blog(), &read, &[]);
        assert_eq!(row.containers[2].by, Some(LinkedBy::FolderRemote));
    }

    #[test]
    fn partial_03_four_of_five_local_images_speak_by_tag() {
        let local = |name: &str| {
            ctr(&format!("demo-blog-{name}-1"))
                .in_stack("demo-blog")
                .with_image(&format!("demo-blog-{name}:81c07de"))
                .in_dir("/srv/demo-blog")
        };
        let read = answer(
            vec![
                local("web"),
                local("api").with_source(key(OTHER_KEY)),
                local("worker"),
                local("cron"),
                local("admin"),
                ctr("demo-db")
                    .in_stack("demo-blog")
                    .with_image("postgres:16.4")
                    .in_dir("/srv/demo-blog"),
            ],
            vec![folder("/srv/demo-blog").with_remote(key(BLOG_KEY))],
        );
        // 남의 저장소 소스 라벨을 지닌 c1과 버전 꼬리표의 c5는 말하지 않습니다.
        assert_eq!(
            pick(&blog(), &read, &[]),
            spoken(
                "81c07de",
                CommitSource::ImageTag,
                &[
                    (0, "81c07de"),
                    (2, "81c07de"),
                    (3, "81c07de"),
                    (4, "81c07de")
                ]
            )
        );
        let row = row_for(&blog(), &read, &[]);
        assert_eq!(row.containers.len(), 6);
        assert!(
            row.containers
                .iter()
                .all(|c| c.by == Some(LinkedBy::FolderRemote))
        );
    }

    #[test]
    fn partial_04_a_label_speaker_in_its_own_folder_is_not_partial() {
        let a40 = "a".repeat(40);
        let a40 = a40.as_str();
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_source(key(BLOG_KEY))
                    .with_revision(a40)
                    .with_image("demo-blog-web:latest")
                    .in_dir("/srv/demo-blog"),
                ctr("demo-blog-db-1")
                    .in_stack("demo-blog-live")
                    .with_image("postgres:16")
                    .in_dir("/srv/demo-blog"),
            ],
            vec![folder("/srv/demo-blog").with_remote(key(BLOG_KEY))],
        );
        // 라벨로 말했으나 이 저장소의 폴더에서 돌아 소스 라벨로만 닿은 것이 아닙니다.
        assert_eq!(
            pick(&blog(), &read, &[]),
            spoken(a40, CommitSource::ImageLabel, &[(0, a40)])
        );
    }

    #[test]
    fn partial_05_a_single_label_speaker_is_not_partial() {
        let a40 = "a".repeat(40);
        let a40 = a40.as_str();
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .with_source(key(BLOG_KEY))
                    .with_revision(a40)
                    .with_image("demo-blog-web:latest"),
            ],
            vec![],
        );
        assert_eq!(
            pick(&blog(), &read, &[]),
            spoken(a40, CommitSource::ImageLabel, &[(0, a40)])
        );
    }

    #[test]
    fn partial_05_a_label_speaker_beside_a_silent_side_db_is_not_partial() {
        let a40 = "a".repeat(40);
        let a40 = a40.as_str();
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_source(key(BLOG_KEY))
                    .with_revision(a40)
                    .with_image("demo-blog-web:latest"),
                ctr("demo-blog-db-1")
                    .in_stack("demo-blog-live")
                    .with_image("postgres:16"),
            ],
            vec![],
        );
        // 소스 라벨로만 닿은 컨테이너가 말했어도, 말하지 않은 것이 곁 컨테이너뿐이면 (가)·(나)·(라) 어느 것도 아닙니다.
        assert_eq!(
            pick(&blog(), &read, &[]),
            spoken(a40, CommitSource::ImageLabel, &[(0, a40)])
        );
        let row = row_for(&blog(), &read, &[]);
        assert_eq!(row.containers[1].by, None);
    }

    #[test]
    fn partial_09_a_caught_side_container_is_not_partial() {
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/demo/demo-blog:sha-aaaaaaa"),
                ctr("demo-blog-worker-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/demo/demo-blog:sha-aaaaaaa"),
                ctr("demo-blog-agent-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/example-org/demo-agent:1"),
            ],
            vec![],
        );
        let caught = &["demo-blog-agent-1"];
        assert_eq!(
            pick(&blog(), &read, caught),
            spoken(
                "aaaaaaa",
                CommitSource::ImageTag,
                &[(0, "aaaaaaa"), (1, "aaaaaaa")]
            )
        );
        // 걸린 컨테이너는 줄에 없고 이미지가 다른 저장소라 표시도 서지 않습니다.
        let row = row_for(&blog(), &read, caught);
        assert_eq!(row.containers.len(), 2);
        assert!(!row.caught_on_image);
    }

    #[test]
    fn partial_10_a_folder_commit_is_never_partial() {
        let a40 = "a".repeat(40);
        let a40 = a40.as_str();
        let read = answer(
            vec![
                ctr("demo-corp-web")
                    .in_stack("demo-blog")
                    .with_image("ghcr.io/demo/demo-blog:latest")
                    .in_dir("/srv/demo-blog"),
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_image("demo-blog-web:latest")
                    .in_dir("/srv/demo-blog"),
            ],
            vec![
                folder("/srv/demo-blog")
                    .with_remote(key(BLOG_KEY))
                    .with_head(a40),
            ],
        );
        let caught = &["demo-corp-web"];
        // 표시가 있어도 값을 폴더에서 읽었으면 거짓입니다.
        assert_eq!(pick(&blog(), &read, caught), folder_commit(a40));
        let row = row_for(&blog(), &read, caught);
        assert!(row.caught_on_image);
        assert_eq!(row.containers.len(), 1);
        assert_eq!(row.containers[0].index, 1);
    }

    #[test]
    fn a_remoteless_project_with_a_silent_db_is_not_partial() {
        let remoteless = project("demo-blog", None);
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_image("demo-blog-web:81c07de")
                    .in_dir("/srv/demo-blog"),
                ctr("demo-blog-db-1")
                    .in_stack("demo-blog")
                    .with_image("postgres:16"),
            ],
            vec![folder("/srv/demo-blog").with_remote(key(OTHER_KEY))],
        );
        // 원격 없는 프로젝트에서는 소스 라벨이 없는 컨테이너가 소스 라벨로만 닿은 것이 되지 않습니다.
        assert_eq!(
            pick(&remoteless, &read, &[]),
            spoken("81c07de", CommitSource::ImageTag, &[(0, "81c07de")])
        );
        let row = row_for(&remoteless, &read, &[]);
        assert_eq!(row.linked_by, Some(LinkedBy::ComposeName));
        assert_eq!(row.containers.len(), 2);
    }

    #[test]
    fn partial_12_one_of_two_images_of_the_repository_is_silent() {
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/demo/demo-blog:sha-aaaaaaa"),
                ctr("demo-blog-worker-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/demo/demo-blog:latest"),
            ],
            vec![],
        );
        let commit = pick(&blog(), &read, &[]);
        assert_eq!(
            commit,
            partly("aaaaaaa", CommitSource::ImageTag, &[(0, "aaaaaaa")])
        );
    }

    #[test]
    fn partial_11_a_worker_image_with_the_same_labels_is_silent() {
        let a40 = "a".repeat(40);
        let a40 = a40.as_str();
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_source(key(BLOG_KEY))
                    .with_revision(a40)
                    .with_image("ghcr.io/demo/demo-blog:1.4"),
                ctr("demo-blog-worker-1")
                    .in_stack("demo-blog-live")
                    .with_source(key(BLOG_KEY))
                    .with_revision(a40)
                    .with_image("ghcr.io/demo/demo-blog-worker:1.4"),
            ],
            vec![],
        );
        assert_eq!(
            pick(&blog(), &read, &[]),
            partly(a40, CommitSource::ImageLabel, &[(0, a40)])
        );
        // 소스 라벨로 이어졌으나 이미지 조건에 걸려 말하지 않습니다.
        let row = row_for(&blog(), &read, &[]);
        assert_eq!(row.containers[1].by, Some(LinkedBy::SourceLabel));
    }

    #[test]
    fn partial_01_a_label_only_speaker_with_silent_folder_containers() {
        let a40 = "a".repeat(40);
        let a40 = a40.as_str();
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_source(key(BLOG_KEY))
                    .with_revision(a40)
                    .with_image("demo-blog-web:latest"),
                ctr("demo-blog-app-1")
                    .in_stack("demo-blog-live")
                    .with_image("demo-blog-app:latest")
                    .in_dir("/srv/demo-blog"),
                ctr("demo-blog-db-1")
                    .in_stack("demo-blog-live")
                    .with_image("postgres:16")
                    .in_dir("/srv/demo-blog"),
            ],
            vec![folder("/srv/demo-blog").with_remote(key(BLOG_KEY))],
        );
        assert_eq!(
            pick(&blog(), &read, &[]),
            partly(a40, CommitSource::ImageLabel, &[(0, a40)])
        );
        // 한 묶음이라 묶음 하나가 통째로 말하지 않은 것이 아니고, 소스 라벨로만 닿은 것으로만 참입니다.
        let row = row_for(&blog(), &read, &[]);
        assert_eq!(row.containers[1].by, Some(LinkedBy::FolderRemote));
        assert_eq!(row.containers[2].by, Some(LinkedBy::FolderRemote));
    }

    #[test]
    fn partial_06_a_caught_container_of_the_same_image() {
        let a40 = "a".repeat(40);
        let a40 = a40.as_str();
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog")
                    .with_source(key(BLOG_KEY))
                    .with_revision(a40)
                    .with_image("ghcr.io/demo/demo-blog:1.4"),
                ctr("demo-corp-web")
                    .in_stack("demo-blog")
                    .with_image("ghcr.io/demo/demo-blog:1.4"),
            ],
            vec![],
        );
        let caught = &["demo-corp-web"];
        assert_eq!(
            pick(&blog(), &read, caught),
            partly(a40, CommitSource::ImageLabel, &[(0, a40)])
        );
        // 걸린 컨테이너는 줄에 없습니다.
        let row = row_for(&blog(), &read, caught);
        assert!(row.caught_on_image);
        assert_eq!(row.containers.len(), 1);
    }

    #[test]
    fn partial_07_only_one_of_two_stacks_speaks() {
        let read = answer(
            vec![
                ctr("demo-prod-web-1")
                    .in_stack("demo-prod")
                    .with_image("demo-prod-web:81c07de")
                    .in_dir("/srv/demo-prod"),
                ctr("demo-staging-web-1")
                    .in_stack("demo-staging")
                    .with_image("demo-staging-web:latest")
                    .in_dir("/srv/demo-staging"),
            ],
            vec![
                folder("/srv/demo-prod").with_remote(key(BLOG_KEY)),
                folder("/srv/demo-staging").with_remote(key(BLOG_KEY)),
            ],
        );
        assert_eq!(
            pick(&blog(), &read, &[]),
            partly("81c07de", CommitSource::ImageTag, &[(0, "81c07de")])
        );
        let row = row_for(&blog(), &read, &[]);
        assert_eq!(row.containers[0].by, Some(LinkedBy::FolderRemote));
        assert_eq!(row.containers[1].by, Some(LinkedBy::FolderRemote));
    }

    #[test]
    fn partial_08_a_silent_stack_of_foreign_images_in_the_same_repository() {
        let read = answer(
            vec![
                ctr("demo-blog-web-1")
                    .in_stack("demo-blog-live")
                    .with_image("ghcr.io/demo/demo-blog:sha-aaaaaaa"),
                ctr("demo-blog-tools-cache-1")
                    .in_stack("demo-blog-tools")
                    .with_image("redis:7")
                    .in_dir("/srv/demo-blog/tools"),
            ],
            vec![
                folder("/srv/demo-blog/tools")
                    .with_remote(key(BLOG_KEY))
                    .under_parent(),
            ],
        );
        assert_eq!(
            pick(&blog(), &read, &[]),
            partly("aaaaaaa", CommitSource::ImageTag, &[(0, "aaaaaaa")])
        );
        let row = row_for(&blog(), &read, &[]);
        assert_eq!(row.containers[1].by, Some(LinkedBy::FolderRemote));
    }
}
