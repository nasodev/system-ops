use crate::update::version::{Candidate, Exact3};
use chrono::{DateTime, Utc};

/// 나온 지 이만큼 지나야 올린다. 버전을 적어 시킨 꼴(`--to`)과 보안 예외만 이것을 넘긴다.
pub const WAIT: chrono::Duration = chrono::Duration::hours(72);

#[derive(Debug, PartialEq, Eq)]
pub enum Picked {
    Go(Exact3),
    Nothing {
        waiting: Option<(Exact3, DateTime<Utc>)>,
    },
}

/// 나온 지 72시간이 지난 후보 가운데 가장 높은 버전이 깔린 것보다 높으면 고른다.
/// 아니면 아직 때가 안 된 높은 후보 가운데 되는 때가 가장 이른 것을 알린다.
pub fn pick(candidates: &[Candidate], installed: Exact3, now: DateTime<Utc>) -> Picked {
    let best = candidates
        .iter()
        .filter(|c| c.at + WAIT <= now)
        .map(|c| c.version)
        .max();
    if let Some(version) = best
        && version > installed
    {
        return Picked::Go(version);
    }
    let waiting = candidates
        .iter()
        .filter(|c| c.version > installed && c.at + WAIT > now)
        .map(|c| (c.at + WAIT, std::cmp::Reverse(c.version)))
        .min()
        .map(|(when, std::cmp::Reverse(version))| (version, when));
    Picked::Nothing { waiting }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update::version::{Candidate, Exact3, npm_candidates};
    use chrono::Duration as D;

    fn now() -> DateTime<Utc> {
        "2026-12-18T03:04:05Z".parse().unwrap()
    }

    fn v(text: &str) -> Exact3 {
        Exact3::parse(text).unwrap()
    }

    fn c(version: &str, ago: D) -> Candidate {
        Candidate {
            version: v(version),
            at: now() - ago,
        }
    }

    #[test]
    fn only_young_versions_mean_nothing_and_say_when() {
        let young = c("2.1.98", D::days(1));
        assert_eq!(
            pick(std::slice::from_ref(&young), v("2.1.97"), now()),
            Picked::Nothing {
                waiting: Some((v("2.1.98"), young.at + WAIT))
            }
        );
    }

    #[test]
    fn the_highest_of_the_old_enough_wins() {
        let list = [
            c("2.1.98", D::days(5)),
            c("2.1.99", D::days(4)),
            c("2.1.100", D::days(1)),
            c("2.1.90", D::days(3)),
        ];
        assert_eq!(pick(&list, v("2.1.97"), now()), Picked::Go(v("2.1.99")));
    }

    #[test]
    fn lower_or_equal_to_installed_means_nothing() {
        assert_eq!(
            pick(
                &[c("2.1.98", D::days(5)), c("2.1.99", D::days(5))],
                v("2.1.99"),
                now()
            ),
            Picked::Nothing { waiting: None }
        );
    }

    #[test]
    fn exactly_72_hours_is_old_enough() {
        assert_eq!(
            pick(&[c("2.1.98", D::hours(72))], v("2.1.97"), now()),
            Picked::Go(v("2.1.98"))
        );
        assert!(matches!(
            pick(
                &[c("2.1.98", D::hours(72) - D::seconds(1))],
                v("2.1.97"),
                now()
            ),
            Picked::Nothing { waiting: Some(_) }
        ));
    }

    #[test]
    fn a_future_date_is_not_old_enough() {
        let future = c("2.1.98", -D::days(5));
        assert_eq!(
            pick(std::slice::from_ref(&future), v("2.1.97"), now()),
            Picked::Nothing {
                waiting: Some((v("2.1.98"), future.at + WAIT))
            }
        );
    }

    #[test]
    fn a_young_version_below_the_installed_one_is_not_waiting() {
        assert_eq!(
            pick(&[c("2.1.98", D::days(1))], v("2.1.99"), now()),
            Picked::Nothing { waiting: None }
        );
    }

    #[test]
    fn of_two_that_open_at_the_same_instant_the_higher_is_waiting() {
        let (low, high) = (c("2.1.98", D::days(1)), c("2.1.99", D::days(1)));
        assert_eq!(
            pick(&[low, high.clone()], v("2.1.97"), now()),
            Picked::Nothing {
                waiting: Some((v("2.1.99"), high.at + WAIT))
            }
        );
    }

    #[test]
    fn waiting_is_the_one_that_opens_first() {
        let (two, one) = (c("2.1.98", D::days(2)), c("2.1.99", D::days(1)));
        assert_eq!(
            pick(&[one, two.clone()], v("2.1.97"), now()),
            Picked::Nothing {
                waiting: Some((v("2.1.98"), two.at + WAIT))
            }
        );
    }

    #[test]
    fn no_candidates_mean_nothing_without_waiting() {
        assert_eq!(
            pick(&[], v("2.1.97"), now()),
            Picked::Nothing { waiting: None }
        );
    }

    #[test]
    fn a_withdrawn_version_gives_way_to_the_one_below() {
        let five = (now() - D::days(5)).to_rfc3339();
        let doc = serde_json::json!({"dist-tags": {"latest": "2.1.99"}, "versions": {"2.1.98": {}, "2.1.99": {"deprecated": "demo"}}, "time": {"2.1.98": five, "2.1.99": five}});
        assert_eq!(
            pick(
                &npm_candidates(&doc.to_string()).unwrap(),
                v("2.1.97"),
                now()
            ),
            Picked::Go(v("2.1.98"))
        );
    }
}
