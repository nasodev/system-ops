// 모은 git 정보를 점검 규칙에 대어 finding 목록을 만듭니다.
// finding에는 메일·계정 이름·토큰·주소·절대 경로를 넣지 않습니다.

use chrono::{DateTime, Utc};

use crate::collect::git::GitInfo;
use crate::model::{Category, Finding, Menu, ProjectRef, Severity};

// 점검에 필요한 정보 묶음입니다.
// 'a (라이프타임): 이 구조체가 빌려 온 값들보다 오래 살 수 없다는 표시입니다.
pub struct ProjectContext<'a> {
    pub project: ProjectRef<'a>,
    pub git: Option<&'a GitInfo>,
}

// 프로젝트 하나를 점검합니다. 지금 남은 규칙은 원격 주소의 토큰 하나뿐입니다.
// git 폴더가 아니면 점검할 것이 없어 빈 목록입니다.
pub fn evaluate_project(ctx: &ProjectContext, now: DateTime<Utc>) -> Vec<Finding> {
    // Option을 Vec으로 바꿉니다. (None은 빈 목록, Some은 하나짜리 목록)
    token_rule(ctx, now).into_iter().collect()
}

// 같은 형식의 id와 공통 필드를 가진 finding 틀을 만듭니다.
fn base_finding(
    ctx: &ProjectContext,
    rule: &str,
    severity: Severity,
    category: Category,
    title: &str,
    now: DateTime<Utc>,
) -> Finding {
    let id = format!("{rule}:{}", ctx.project.name);
    Finding::new(
        &id,
        ctx.project.scope,
        Menu::Project,
        severity,
        category,
        title,
        now,
    )
    .with_project(ctx.project.name)
}

// 원격 주소에 토큰이 들어 있으면 urgent입니다. 원격마다 이름만 evidence에 적습니다.
fn token_rule(ctx: &ProjectContext, now: DateTime<Utc>) -> Option<Finding> {
    // `?`: git이 None이면 여기서 None을 돌려주고 끝냅니다.
    let git = ctx.git?;
    let evidence: Vec<String> = git
        .remotes
        .iter()
        .filter(|r| r.has_credentials)
        .map(|r| format!("remote: {}", r.name))
        .collect();
    if evidence.is_empty() {
        return None;
    }
    Some(
        base_finding(
            ctx,
            "git.token-in-remote",
            Severity::Urgent,
            Category::Secrets,
            "원격 주소에 토큰이 들어 있음",
            now,
        )
        .with_evidence(evidence)
        .with_suggestion("토큰 없는 주소로 바꾸고 토큰은 폐기하세요"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collect::git::{ReadFrom, classify_remote};
    use crate::model::Scope;
    use chrono::TimeZone;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 3, 0, 0, 0).unwrap()
    }

    fn git_with_remotes(remotes: &[(&str, &str)]) -> GitInfo {
        GitInfo {
            branch: Some("main".into()),
            head: None,
            remotes: remotes
                .iter()
                .map(|(name, url)| classify_remote(name, url))
                .collect(),
            last_commit_at: None,
            from: ReadFrom::Folder,
            fetched_at: None,
        }
    }

    fn run(scope: Scope, git: Option<GitInfo>) -> Vec<Finding> {
        let ctx = ProjectContext {
            project: ProjectRef { name: "app", scope },
            git: git.as_ref(),
        };
        evaluate_project(&ctx, now())
    }

    #[test]
    fn token_in_remote_is_urgent_and_hides_token() {
        let f = run(
            Scope::Personal,
            Some(git_with_remotes(&[(
                "origin",
                "https://demo:fake-token@example.com/demo/app.git",
            )])),
        );
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].id, "git.token-in-remote:app");
        assert_eq!(f[0].project.as_deref(), Some("app"));
        assert_eq!(f[0].severity, Severity::Urgent);
        assert_eq!(f[0].evidence, vec!["remote: origin"]);
        assert!(!serde_json::to_string(&f).unwrap().contains("fake-token"));
    }

    #[test]
    fn only_the_token_rule_is_left() {
        // 원격이 없는 저장소는 원격이 없다는 이유로 결과를 내지 않습니다.
        // (고치던 파일, 안 올린 커밋, 계정 같은 정보는 이제 모으지도 않습니다)
        assert!(run(Scope::Personal, Some(git_with_remotes(&[]))).is_empty());
        // 토큰 없는 원격만 있어도 결과가 없습니다.
        let clean = git_with_remotes(&[("origin", "git@github-alias:o/r.git")]);
        assert!(run(Scope::Personal, Some(clean)).is_empty());
        // git 폴더가 아니면 점검할 것이 없습니다.
        assert!(run(Scope::Personal, None).is_empty());
    }

    #[test]
    fn token_in_remote_keeps_its_name_category_and_severity() {
        let git = git_with_remotes(&[
            ("origin", "https://demo:fake-token@example.com/demo/app.git"),
            ("mirror", "git@github-alias:o/r.git"),
        ]);
        let f = run(Scope::Company, Some(git));
        assert_eq!(f.len(), 1);
        assert!(f[0].id.starts_with("git.token-in-remote:"));
        assert_eq!(
            (f[0].category, f[0].severity, f[0].scope),
            (Category::Secrets, Severity::Urgent, Scope::Company)
        );
        // 토큰이 든 원격만 이름으로 적습니다.
        assert_eq!(f[0].evidence, vec!["remote: origin"]);
    }
}
