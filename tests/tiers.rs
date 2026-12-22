//! Tiers: up at once, down after the grace, and `rewards:tiers` on servers at once.

mod common;

use common::{Cluster, User, application, cluster_with, user};
use laravel::event::{self, EventFake};
use laravel::testing::MakesConsoleRequests;
use laravel_rewards::TierChanged;
use laravel_rewards::prelude::*;

/// `n` servers with a grace of `grace` days.
async fn servers(n: usize, grace: &str) -> Cluster {
    servers_with(n, &[("REWARDS_TIER_GRACE_DAYS", grace)]).await
}

/// `n` servers with silver at 1,000 points and gold at 5,000, a 100-point `review`, `envs`, and
/// the clock at the start of 2026.
async fn servers_with(n: usize, envs: &[(&str, &str)]) -> Cluster {
    let cluster = cluster_with(n, |url, _| {
        application(url)
            .with_envs(envs.iter().copied())
            .with_providers(|providers| {
                providers.add(
                    RewardsServiceProvider::new()
                        .rule(Rule::new("review").points(100))
                        .tier(Tier::new("gold", 5_000).perk("free_shipping"))
                        .tier(Tier::new("silver", 1_000).multiplier(1.25)),
                );
            })
    })
    .await;
    cluster.travel_to("2026-01-05T09:00:00Z");
    cluster
}

/// An event fake on every server, as each records only what it dispatched itself.
async fn fakes(cluster: &Cluster) -> Vec<EventFake> {
    let mut fakes = Vec::new();
    for i in 0..cluster.apps.len() {
        fakes.push(cluster.on(i, async || event::fake()).await);
    }
    fakes
}

/// Every `TierChanged` the servers dispatched, as `(from, to)`.
fn changes(fakes: &[EventFake]) -> Vec<(Option<String>, Option<String>)> {
    fakes
        .iter()
        .flat_map(|fake| fake.dispatched::<TierChanged>())
        .map(|changed| (changed.from.clone(), changed.to.clone()))
        .collect()
}

fn tier(name: &str) -> Option<String> {
    Some(name.to_owned())
}

/// `rewards:tiers` on every server at once.
async fn tiers_everywhere(cluster: &Cluster) {
    let apps = cluster.apps.clone();
    cluster
        .race(apps.len(), move |i| {
            let app = apps[i].clone();
            Box::pin(async move {
                app.command("rewards:tiers").await.assert_successful();
            })
        })
        .await;
}

async fn account(cluster: &Cluster, owner: &User) -> PointsAccount {
    cluster
        .on(0, async || owner.points_account().await.unwrap().unwrap())
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn earning_past_a_threshold_moves_up_at_once() {
    let cluster = servers(1, "30").await;
    let events = fakes(&cluster).await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            Rewards::award(&taylor, 600).await.unwrap();
            assert_eq!(taylor.tier().await.unwrap(), None);

            Rewards::award(&taylor, 500).await.unwrap();
            assert_eq!(taylor.tier().await.unwrap().unwrap().name, "silver");
            let account = taylor.points_account().await.unwrap().unwrap();
            assert_eq!(
                account.tier_since.map(|at| at.to_string()).as_deref(),
                Some("2026-01-05T09:00:00Z")
            );

            // Straight past gold, then more at gold, which changes nothing...
            Rewards::award(&taylor, 4_000).await.unwrap();
            Rewards::award(&taylor, 10).await.unwrap();
            assert!(taylor.has_perk("free_shipping").await.unwrap());
        })
        .await;
    assert_eq!(
        changes(&events),
        [(None, tier("silver")), (tier("silver"), tier("gold"))]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tier_is_kept_through_its_grace_then_dropped_by_rewards_tiers() {
    let cluster = servers(1, "30").await;
    let (taylor, abigail) = cluster
        .on(0, async || {
            let (taylor, abigail) = (user("Taylor").await, user("Abigail").await);
            Rewards::award(&taylor, 1_200).await.unwrap();
            Rewards::award(&abigail, 1_200).await.unwrap();
            (taylor, abigail)
        })
        .await;
    let events = fakes(&cluster).await;

    // A year and a day on, neither has earned silver's points in the last 365 days...
    cluster.travel_to("2027-01-06T09:00:00Z");
    tiers_everywhere(&cluster).await;
    for owner in [&taylor, &abigail] {
        let account = account(&cluster, owner).await;
        assert_eq!(account.tier.as_deref(), Some("silver"));
        assert_eq!(
            account.tier_grace_until.map(|at| at.to_string()).as_deref(),
            Some("2027-02-04T09:00:00Z")
        );
    }

    // Abigail earns it back inside the grace, and keeps it...
    cluster.travel_to("2027-02-01T09:00:00Z");
    cluster
        .on(0, async || Rewards::award(&abigail, 1_000).await.unwrap())
        .await;
    tiers_everywhere(&cluster).await;
    let kept = account(&cluster, &abigail).await;
    assert_eq!(kept.tier.as_deref(), Some("silver"));
    assert_eq!(kept.tier_grace_until, None);
    assert_eq!(
        account(&cluster, &taylor).await.tier.as_deref(),
        Some("silver")
    );
    assert_eq!(changes(&events), []);

    // ...and Taylor drops once the grace is over.
    cluster.travel_to("2027-02-06T09:00:00Z");
    tiers_everywhere(&cluster).await;
    let dropped = account(&cluster, &taylor).await;
    assert_eq!(
        (dropped.tier, dropped.tier_since, dropped.tier_grace_until),
        (None, None, None)
    );
    assert_eq!(changes(&events), [(tier("silver"), None)]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_no_grace_reversed_points_drop_a_tier_at_once() {
    let cluster = servers(1, "0").await;
    let taylor = cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            Rewards::award(&taylor, 1_200).await.unwrap();
            // A refund's reversal, as step 2's `Rewards::reverse` writes it...
            let account = taylor.points_account().await.unwrap().unwrap();
            LedgerEntry::create()
                .account_id(account.id)
                .organization_id(account.organization_id)
                .kind(EntryKind::Reversed)
                .points(-300)
                .balance(900)
                .metadata(serde_json::json!({}))
                .await
                .unwrap();
            taylor
        })
        .await;
    let events = fakes(&cluster).await;
    tiers_everywhere(&cluster).await;
    assert_eq!(account(&cluster, &taylor).await.tier, None);
    assert_eq!(changes(&events), [(tier("silver"), None)]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn servers_earning_at_once_change_the_tier_once_per_threshold() {
    let cluster = servers(4, "30").await;
    let events = fakes(&cluster).await;
    let taylor = cluster.on(0, async || user("Taylor").await).await;
    let results = cluster
        .race(40, |_| {
            let taylor = taylor.clone();
            Box::pin(async move { Rewards::award(&taylor, 150).await.map(|_| ()) })
        })
        .await;
    assert!(results.iter().all(Result::is_ok), "{results:?}");

    let account = account(&cluster, &taylor).await;
    assert_eq!(
        (account.balance, account.tier.as_deref()),
        (6_000, Some("gold"))
    );
    let mut changes = changes(&events);
    changes.sort();
    assert_eq!(
        changes,
        [(None, tier("silver")), (tier("silver"), tier("gold"))]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn rewards_tiers_on_every_server_at_once_drops_each_account_once() {
    let cluster = servers(3, "30").await;
    let mut owners = Vec::new();
    for name in ["Taylor", "Abigail", "Nuno", "Jess", "James"] {
        let owner = cluster
            .on(0, async || {
                let owner = user(name).await;
                Rewards::award(&owner, 1_200).await.unwrap();
                owner
            })
            .await;
        owners.push(owner);
    }
    let events = fakes(&cluster).await;

    cluster.travel_to("2027-01-06T09:00:00Z");
    tiers_everywhere(&cluster).await;
    assert_eq!(changes(&events), []);
    cluster.travel_to("2027-02-06T09:00:00Z");
    tiers_everywhere(&cluster).await;

    for owner in &owners {
        assert_eq!(account(&cluster, owner).await.tier, None);
    }
    assert_eq!(changes(&events), vec![(tier("silver"), None); 5]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tier_the_program_no_longer_has_is_left_at_once() {
    let cluster = servers(1, "30").await;
    let taylor = cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            Rewards::award(&taylor, 1_200).await.unwrap();
            let account = taylor.points_account().await.unwrap().unwrap();
            PointsAccount::query()
                .filter(PointsAccount::id.eq(account.id))
                .update()
                .tier(tier("platinum"))
                .await
                .unwrap();
            taylor
        })
        .await;
    let events = fakes(&cluster).await;
    tiers_everywhere(&cluster).await;
    let account = account(&cluster, &taylor).await;
    assert_eq!(
        (account.tier.as_deref(), account.tier_grace_until),
        (Some("silver"), None)
    );
    assert_eq!(changes(&events), [(tier("platinum"), tier("silver"))]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_grace_thats_over_gives_nothing_before_rewards_tiers_runs() {
    let cluster = servers(1, "30").await;
    let taylor = cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            Rewards::award(&taylor, 1_200).await.unwrap();
            taylor
        })
        .await;
    cluster.travel_to("2027-01-06T09:00:00Z");
    tiers_everywhere(&cluster).await;

    // A day past the grace, with no `rewards:tiers` since...
    cluster.travel_to("2027-02-06T09:00:00Z");
    cluster
        .on(0, async || {
            assert_eq!(taylor.tier().await.unwrap(), None);
            let review = Rewards::earn(&taylor, "review").await.unwrap().unwrap();
            assert_eq!(review.points, 100);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_grace_runs_from_when_the_points_age_out_not_from_rewards_tiers() {
    let cluster = servers(1, "30").await;
    let (taylor, abigail) = cluster
        .on(0, async || {
            let (taylor, abigail) = (user("Taylor").await, user("Abigail").await);
            Rewards::award(&taylor, 600).await.unwrap();
            Rewards::award(&abigail, 1_200).await.unwrap();
            (taylor, abigail)
        })
        .await;
    cluster.travel_to("2026-06-01T09:00:00Z");
    cluster
        .on(0, async || Rewards::award(&taylor, 600).await.unwrap())
        .await;

    // January's points aged out on 2027-01-05, leaving Taylor 600, and the grace ended on
    // 2027-02-04, with no `rewards:tiers` since...
    cluster.travel_to("2027-02-09T09:00:00Z");
    cluster
        .on(0, async || {
            assert_eq!(taylor.tier().await.unwrap(), None);
            let review = Rewards::earn(&taylor, "review").await.unwrap().unwrap();
            assert_eq!(review.points, 100);
        })
        .await;
    // ...so the first run drops Abigail at once, rather than starting her grace.
    tiers_everywhere(&cluster).await;
    let dropped = account(&cluster, &abigail).await;
    assert_eq!((dropped.tier, dropped.tier_grace_until), (None, None));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refund_of_spent_points_takes_back_the_tier_they_earned() {
    let cluster = servers_with(
        1,
        &[
            ("REWARDS_TIER_GRACE_DAYS", "0"),
            ("REWARDS_REVERSAL", "up_to_balance"),
        ],
    )
    .await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            Rewards::award(&taylor, 1_200).key("order:1").await.unwrap();
            Rewards::deduct(&taylor, 1_200).await.unwrap();
            assert_eq!(taylor.tier().await.unwrap().unwrap().name, "silver");

            // Nothing left to take back, so the refund forgives the 1,200...
            Rewards::reverse(&taylor, "order:1").await.unwrap();
            assert_eq!(taylor.points().await.unwrap(), 0);
            assert_eq!(taylor.tier().await.unwrap(), None);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reversal_that_takes_a_tier_away_drops_it_at_once() {
    let cluster = servers(1, "30").await;
    let events = fakes(&cluster).await;
    let abigail = cluster
        .on(0, async || {
            // Points earned and taken back have no grace...
            let taylor = user("Taylor").await;
            Rewards::award(&taylor, 1_200).key("order:1").await.unwrap();
            Rewards::reverse(&taylor, "order:1").await.unwrap();
            let dropped = taylor.points_account().await.unwrap().unwrap();
            assert_eq!((dropped.tier, dropped.tier_grace_until), (None, None));
            let abigail = user("Abigail").await;
            Rewards::award(&abigail, 1_200).await.unwrap();
            abigail
        })
        .await;
    // ...and a refund in the grace of points ageing out leaves the grace as it was.
    cluster.travel_to("2027-01-06T09:00:00Z");
    tiers_everywhere(&cluster).await;
    cluster
        .on(0, async || {
            Rewards::award(&abigail, 100).key("order:2").await.unwrap();
            Rewards::reverse(&abigail, "order:2").await.unwrap();
        })
        .await;
    let kept = account(&cluster, &abigail).await;
    assert_eq!(
        (
            kept.tier.as_deref(),
            kept.tier_grace_until.map(|at| at.to_string()).as_deref()
        ),
        (Some("silver"), Some("2027-02-04T09:00:00Z"))
    );
    assert_eq!(
        changes(&events),
        [
            (None, tier("silver")),
            (tier("silver"), None),
            (None, tier("silver"))
        ]
    );
}
