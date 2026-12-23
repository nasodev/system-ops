// 서버에 떠 있는 것의 판정입니다. 읽은 답(crate::reach::deploy)을 등록한 프로젝트에 잇고, 반영된 커밋을 고르고,
// 이 맥의 기준 가지와 견주고, 회사·막힌 프로젝트의 것을 걸러 보고서의 묶음으로 옮깁니다.
// 다시 내보내기를 두지 않습니다. 다른 모듈은 crate::deploy::commit::Commit처럼 파일의 이름까지 적어 부릅니다.

pub mod assemble;
pub mod commit;
pub mod compare;
pub mod guard;
pub mod keep;
pub mod link;
#[cfg(test)]
pub(crate) mod testkit;
pub mod unregistered;

use crate::reach::deploy::{ContainerRead, DeployRead, RepoRead, SeenRemote};
use crate::repo_key::{RepoKey, image_repo, parse_key};
use crate::repo_ref::RepoRef;
use std::cmp::Ordering;

// 컨테이너 하나의 신원 셋입니다. 견주는 데는 저장소(repo)만 쓰고, 호스트는 줄에 적을 호스트를 정할 때 씁니다.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ident {
    // 소스 라벨이 열쇠일 때 그 열쇠입니다.
    pub src: Option<RepoKey>,
    // ghcr.io 이미지 이름에서 읽은 저장소입니다.
    pub img: Option<RepoRef>,
    // 컨테이너의 폴더 기록의 원격이 열쇠일 때 그 열쇠입니다. 그 폴더가 저장소의 아래 폴더여도 냅니다.
    pub dir: Option<RepoKey>,
}

// 컨테이너의 신원 셋을 읽습니다. 없음과 읽지 못함은 신원이 아닙니다.
pub fn ident(c: &ContainerRead, read: &DeployRead) -> Ident {
    Ident {
        src: key_of(&c.source),
        img: c.image.as_deref().and_then(image_repo),
        dir: repo_of(c, read).and_then(|repo| key_of(&repo.remote)),
    }
}

// 세 값 가운데 열쇠만 읽습니다.
fn key_of(seen: &SeenRemote) -> Option<RepoKey> {
    match seen {
        SeenRemote::Key(text) => parse_key(text),
        SeenRemote::None | SeenRemote::Unreadable => None,
    }
}

// 컨테이너의 폴더와 글자까지 같은 폴더 기록입니다. 폴더가 없거나 기록이 오지 않았으면 None입니다.
pub fn repo_of<'a>(c: &ContainerRead, read: &'a DeployRead) -> Option<&'a RepoRead> {
    record_of(c.working_dir.as_deref()?, read)
}

// 경로와 글자까지 같은 첫 폴더 기록입니다. 그 폴더의 기록이 오지 않았으면 None입니다.
pub fn record_of<'a>(path: &str, read: &'a DeployRead) -> Option<&'a RepoRead> {
    read.repos.iter().find(|repo| repo.working_dir == path)
}

// 컨테이너가 든 묶음입니다.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StackKey<'a> {
    // compose 묶음 이름입니다. 글자 그대로 같은 이름끼리 한 묶음입니다.
    Compose(&'a str),
    // compose 없이 뜬 컨테이너 하나입니다. 답의 자리 번호입니다.
    Lone(usize),
}

pub fn stack_key(read: &DeployRead, index: usize) -> StackKey<'_> {
    match read.containers[index].compose_project.as_deref() {
        Some(name) => StackKey::Compose(name),
        None => StackKey::Lone(index),
    }
}

// 묶음마다 컨테이너의 자리 번호를 모읍니다. 묶음은 첫 컨테이너가 답에 나온 차례이고 번호는 오름차순입니다.
// 걸린 컨테이너도 가리지 않고 넣습니다.
pub fn stacks(read: &DeployRead) -> Vec<Vec<usize>> {
    let mut keys: Vec<StackKey<'_>> = Vec::new();
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (index, _) in read.containers.iter().enumerate() {
        let key = stack_key(read, index);
        match keys.iter().position(|seen| *seen == key) {
            Some(at) => groups[at].push(index),
            None => {
                keys.push(key);
                groups.push(vec![index]);
            }
        }
    }
    groups
}

// 이름 순입니다. ASCII 대소문자를 가리지 않고 견주고, 같으면 글자 그대로 견줍니다.
pub fn name_order(a: &str, b: &str) -> Ordering {
    let a_folded = a.bytes().map(|byte| byte.to_ascii_lowercase());
    let b_folded = b.bytes().map(|byte| byte.to_ascii_lowercase());
    a_folded.cmp(b_folded).then_with(|| a.cmp(b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::deploy::testkit::{answer, ctr, folder, key};

    fn repo(owner: &str, name: &str) -> RepoRef {
        RepoRef {
            owner: owner.to_string(),
            name: name.to_string(),
        }
    }

    #[test]
    fn a_container_has_up_to_three_identities() {
        let read = answer(
            vec![
                // 셋 다 있습니다. 폴더는 저장소의 아래 폴더이고 그 원격의 호스트는 대소문자가 섞였습니다.
                ctr("demo-blog-web-1")
                    .with_source(key("github.com demo/demo-blog"))
                    .with_image("ghcr.io/demo/demo-blog:1.4")
                    .in_dir("/srv/demo-blog/deploy"),
                // 소스 라벨과 폴더의 원격을 읽지 못했고 이미지는 ghcr.io 밖입니다.
                ctr("demo-db")
                    .with_source(SeenRemote::Unreadable)
                    .with_image("docker.io/library/postgres:16")
                    .in_dir("/srv/demo-db"),
                // 폴더의 원격이 없습니다.
                ctr("demo-cache").in_dir("/srv/demo-cache"),
                // 폴더 기록이 오지 않은 폴더입니다.
                ctr("demo-proxy").in_dir("/srv/demo-proxy"),
            ],
            vec![
                folder("/srv/demo-blog/deploy")
                    .with_remote(key("GitHub.com Demo/Demo-Blog"))
                    .under_parent(),
                folder("/srv/demo-db").with_remote(SeenRemote::Unreadable),
                folder("/srv/demo-cache"),
            ],
        );
        let c = &read.containers;
        assert_eq!(
            ident(&c[0], &read),
            Ident {
                src: Some(RepoKey {
                    host: "github.com".to_string(),
                    repo: repo("demo", "demo-blog"),
                }),
                img: Some(repo("demo", "demo-blog")),
                dir: Some(RepoKey {
                    host: "GitHub.com".to_string(),
                    repo: repo("demo", "demo-blog"),
                }),
            }
        );
        let none = Ident {
            src: None,
            img: None,
            dir: None,
        };
        for other in &c[1..] {
            assert_eq!(ident(other, &read), none, "{}", other.name);
        }
        // 폴더 기록은 글자까지 같은 폴더의 것만입니다.
        assert_eq!(repo_of(&c[0], &read), Some(&read.repos[0]));
        assert_eq!(repo_of(&c[3], &read), None);
        assert_eq!(
            repo_of(&ctr("demo-x").in_dir("/srv/demo-cache/"), &read),
            None
        );
        assert_eq!(repo_of(&ctr("demo-y"), &read), None);
    }

    #[test]
    fn stacks_follow_the_compose_project_name() {
        let read = answer(
            vec![
                ctr("demo-blog-web-1").in_stack("demo-blog"),
                ctr("demo-proxy"),
                ctr("demo-blog-db-1").in_stack("demo-blog"),
                ctr("demo-blog-worker-1").in_stack("Demo-Blog"),
                ctr("demo-cache"),
            ],
            vec![],
        );
        // 대소문자만 다른 묶음 이름은 다른 묶음입니다. compose 없이 뜬 컨테이너는 하나가 한 묶음입니다.
        assert_eq!(stacks(&read), vec![vec![0, 2], vec![1], vec![3], vec![4]]);
        assert_eq!(stack_key(&read, 0), StackKey::Compose("demo-blog"));
        assert_eq!(stack_key(&read, 1), StackKey::Lone(1));
        assert_ne!(stack_key(&read, 3), stack_key(&read, 0));
        assert_eq!(stacks(&answer(vec![], vec![])), Vec::<Vec<usize>>::new());
    }

    #[test]
    fn name_order_ignores_ascii_case_then_compares_text() {
        let mut names = ["demo-b", "Zeta", "demo-a", "alpha", "Demo-a"];
        names.sort_by(|a, b| name_order(a, b));
        assert_eq!(names, ["alpha", "Demo-a", "demo-a", "demo-b", "Zeta"]);
        assert_eq!(name_order("demo", "demo"), Ordering::Equal);
    }
}
