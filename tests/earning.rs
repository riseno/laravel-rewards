//! Earning: rules, caps and multipliers, refunds that take points back, and expiry, on
//! one server and on many at once.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{Cluster, User, application, cluster_of, cluster_with, error, user};
use laravel::event;
use laravel::testing::MakesConsoleRequests;
use laravel_rewards::prelude::*;
use laravel_rewards::{PointsEarned, PointsExpired, PointsExpiringSoon, PointsReversed};
use tokio::sync::Mutex;

/// Ten servers hold up to 40 connections and PostgreSQL allows 100 clients, so the races take
/// turns.
static RACES: Mutex<()> = Mutex::const_new(());

/// A review gives 10 points, 25 a day at most; a purchase 1 point a dollar; a referral 10, 50 in
/// all; a visit 5, 10 in any 7 days; a coffee 10, 10 a day in New York; and silver multiplies
/// them by 1.25.
fn program() -> RewardsServiceProvider {
    RewardsServiceProvider::new()
        .rule(Rule::new("review").points(10).cap(25, Period::Day))
        .rule(
            Rule::new("coffee")
                .points(10)
                .cap(10, Period::Day)
                .in_timezone("America/New_York"),
        )
        .rule(Rule::new("purchase").per(usd("1.00"), 1))
        .rule(Rule::new("referral").points(10).cap(50, Period::Lifetime))
        .rule(Rule::new("visit").points(5).cap(10, Period::Days(7)))
        .tier(Tier::new("silver", 1_000).multiplier(1.25))
}

fn usd(amount: &str) -> Money {
    Money::of(amount, "USD").unwrap()
}

async fn shop(n: usize, at: &str) -> Cluster {
    let cluster = cluster_of(n, program()).await;
    cluster.travel_to(at);
    cluster
}

async fn one() -> Cluster {
    shop(1, "2026-12-11T09:30:00Z").await
}

/// The owner's entries, oldest first, each one's balance checked against the one before it.
async fn ledger(owner: &User) -> Vec<LedgerEntry> {
    let mut entries = owner.points_history().get().await.unwrap();
    entries.reverse();
    let mut balance = 0;
    for entry in &entries {
        balance += entry.points;
        assert_eq!(entry.balance, balance, "entry {} lost an update", entry.id);
    }
    entries
}

/// 100 points that expire on 2027-01-01 and 50 on 2027-06-01, and 60 of the first spent.
async fn two_lots(cluster: &Cluster, owner: &User) {
    cluster.travel_to("2026-01-01T00:00:00Z");
    Rewards::earn(owner, "purchase")
        .spend(usd("100.00"))
        .key("order:1")
        .await
        .unwrap();
    cluster.travel_to("2026-06-01T00:00:00Z");
    Rewards::earn(owner, "purchase")
        .spend(usd("50.00"))
        .key("order:2")
        .await
        .unwrap();
    Rewards::deduct(owner, 60).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_rule_gives_its_points_times_the_tiers_multiplier() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let events = event::fake();
            let taylor = user("Taylor").await;
            let review = Rewards::earn(&taylor, "review").await.unwrap().unwrap();
            assert_eq!(
                (review.kind, review.points, review.reason.as_deref()),
                (EntryKind::Earned, 10, Some("review"))
            );
            assert_eq!(review.spend_amount, None);

            // A point for each whole dollar, and the spend kept for a refund...
            let purchase = Rewards::earn(&taylor, "purchase")
                .spend(usd("42.50"))
                .key("order:1")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(purchase.points, 42);
            assert_eq!(
                (purchase.spend_amount, purchase.spend_currency.as_deref()),
                (Some(4250), Some("USD"))
            );

            // Silver's 10 × 1.25, rounded down once...
            let account = taylor.points_account().await.unwrap().unwrap();
            PointsAccount::query()
                .filter(PointsAccount::id.eq(account.id))
                .update()
                .tier(Some("silver".to_owned()))
                .await
                .unwrap();
            let silver = Rewards::earn(&taylor, "purchase")
                .spend(usd("10.00"))
                .await
                .unwrap()
                .unwrap();
            assert_eq!(silver.points, 12);
            assert_eq!(taylor.points().await.unwrap(), 64);
            events.assert_dispatched_times::<PointsEarned>(3);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cap_gives_what_it_leaves_then_refuses_until_the_next_period() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            let mut points = Vec::new();
            for _ in 0..3 {
                points.push(
                    Rewards::earn(&taylor, "review")
                        .await
                        .unwrap()
                        .unwrap()
                        .points,
                );
            }
            assert_eq!(points, [10, 10, 5]);
            let capped = Rewards::earn(&taylor, "review").await.unwrap_err();
            assert_eq!(
                error(&capped),
                Error::CapReached {
                    rule: "review".to_owned(),
                    resets_at: Some("2026-12-12T00:00:00Z".parse().unwrap()),
                    timezone: "UTC".to_owned(),
                }
            );
            assert!(capped.is_cap_reached());
            assert_eq!(taylor.points().await.unwrap(), 25);

            Rewards::earn(&taylor, "visit").await.unwrap();

            cluster.travel_to("2026-12-12T00:00:00Z");
            let tomorrow = Rewards::earn(&taylor, "review").await.unwrap().unwrap();
            assert_eq!(tomorrow.points, 10);
            // A rolling cap gives again as its oldest points leave it.
            Rewards::earn(&taylor, "visit").await.unwrap();
            let visits = Rewards::earn(&taylor, "visit").await.unwrap_err();
            assert_eq!(
                error(&visits),
                Error::CapReached {
                    rule: "visit".to_owned(),
                    resets_at: Some("2026-12-18T09:30:00Z".parse().unwrap()),
                    timezone: "UTC".to_owned(),
                }
            );
            cluster.travel_to("2026-12-18T10:00:00Z");
            let visit = Rewards::earn(&taylor, "visit").await.unwrap().unwrap();
            assert_eq!(visit.points, 5);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cap_in_a_time_zone_rolls_over_at_its_midnight_on_a_day_of_23_hours() {
    // 11:30 pm on Saturday 13 March 2027 in New York, the 14th in UTC; the clocks go forward at
    // 2 am...
    let cluster = shop(1, "2027-03-14T04:30:00Z").await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            Rewards::earn(&taylor, "coffee").await.unwrap();
            let capped = Rewards::earn(&taylor, "coffee").await.unwrap_err();
            let midnight = |at: &str| Error::CapReached {
                rule: "coffee".to_owned(),
                resets_at: Some(at.parse().unwrap()),
                timezone: "America/New_York".to_owned(),
            };
            assert_eq!(error(&capped), midnight("2027-03-14T05:00:00Z"));
            assert_eq!(
                error(&capped).message(),
                "You've earned all the points this gives until 2027-03-14 00:00 America/New_York."
            );

            // Midnight in New York, still the 14th in UTC, is a new day...
            cluster.travel_to("2027-03-14T05:00:00Z");
            Rewards::earn(&taylor, "coffee").await.unwrap().unwrap();
            let capped = Rewards::earn(&taylor, "coffee").await.unwrap_err();
            assert_eq!(error(&capped), midnight("2027-03-15T04:00:00Z"));
            // ...of 23 hours.
            cluster.travel_to("2027-03-15T03:59:59Z");
            assert!(
                Rewards::earn(&taylor, "coffee")
                    .await
                    .unwrap_err()
                    .is_cap_reached()
            );
            cluster.travel_to("2027-03-15T04:00:00Z");
            Rewards::earn(&taylor, "coffee").await.unwrap().unwrap();
            assert_eq!(taylor.points().await.unwrap(), 30);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_multiplier_stacks_with_the_tiers_rounds_once_and_counts_against_the_cap() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            // Doubled reviews: 20, then the 5 the cap of 25 leaves, then none...
            let mut points = Vec::new();
            for _ in 0..2 {
                let entry = Rewards::earn(&taylor, "review").multiplier(2.0).await;
                points.push(entry.unwrap().unwrap().points);
            }
            assert_eq!(points, [20, 5]);
            let capped = Rewards::earn(&taylor, "review")
                .multiplier(2.0)
                .await
                .unwrap_err();
            assert!(capped.is_cap_reached());

            // Silver's 1.25 × 1.2 × 10 is 15 rounded once, where rounding twice would give 14...
            let account = taylor.points_account().await.unwrap().unwrap();
            PointsAccount::query()
                .filter(PointsAccount::id.eq(account.id))
                .update()
                .tier(Some("silver".to_owned()))
                .await
                .unwrap();
            let purchase = Rewards::earn(&taylor, "purchase")
                .spend(usd("10.00"))
                .multiplier(1.2)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(purchase.points, 15);
            assert_eq!(taylor.points().await.unwrap(), 40);

            // A multiplier of 0 or less, to a thousandth, is refused, and makes no account...
            let riley = user("Riley").await;
            for multiplier in [0.0, -2.0, 0.0004, f64::NAN] {
                let refused = Rewards::earn(&riley, "review")
                    .multiplier(multiplier)
                    .await
                    .unwrap_err();
                assert!(refused.is_invalid(), "{multiplier}");
                assert!(error(&refused).to_string().contains(".multiplier(..)"));
            }
            assert!(riley.points_account().await.unwrap().is_none());
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_multiplied_earn_keys_once_and_a_refund_takes_back_what_it_gave() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            let earned = Rewards::earn(&taylor, "purchase")
                .spend(usd("10.00"))
                .multiplier(2.0)
                .key("order:1")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(earned.points, 20);
            // A retry with another multiplier returns the first entry...
            let again = Rewards::earn(&taylor, "purchase")
                .spend(usd("10.00"))
                .multiplier(3.0)
                .key("order:1")
                .await
                .unwrap()
                .unwrap();
            assert_eq!((again.id, again.points), (earned.id, 20));
            assert_eq!(taylor.points().await.unwrap(), 20);

            // Half the spend refunded takes back half the doubled points, and the rest the rest.
            let half = Rewards::reverse(&taylor, "order:1")
                .refund(usd("5.00"))
                .key("refund:1")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(half.points, -10);
            let rest = Rewards::reverse(&taylor, "order:1").await.unwrap().unwrap();
            assert_eq!(rest.points, -10);
            assert_eq!(taylor.points().await.unwrap(), 0);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_earn_the_rules_cant_give_changes_nothing_and_a_key_earns_once() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            let unknown = Rewards::earn(&taylor, "signup").await.unwrap_err();
            assert_eq!(
                error(&unknown),
                Error::UnknownRule {
                    rule: "signup".to_owned()
                }
            );
            let euros = Rewards::earn(&taylor, "purchase")
                .spend(Money::of("10.00", "EUR").unwrap())
                .await
                .unwrap_err();
            assert_eq!(
                error(&euros),
                Error::WrongCurrency {
                    rule: "purchase".to_owned(),
                    expected: "USD".to_owned(),
                    given: "EUR".to_owned()
                }
            );
            let unspent = Rewards::earn(&taylor, "purchase").await.unwrap_err();
            assert!(unspent.is_invalid());
            assert!(error(&unspent).to_string().contains(".spend(..)"));
            // Less than a dollar earns no point, and writes nothing...
            let cents = Rewards::earn(&taylor, "purchase").spend(usd("0.50")).await;
            assert!(cents.unwrap().is_none());
            assert!(taylor.points_history().get().await.unwrap().is_empty());

            let first = Rewards::earn(&taylor, "review")
                .key("review:1")
                .await
                .unwrap()
                .unwrap();
            let events = event::fake();
            let again = Rewards::earn(&taylor, "review")
                .key("review:1")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(again.id, first.id);
            events.assert_nothing_dispatched();
            assert_eq!(taylor.points().await.unwrap(), 10);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reversal_takes_back_all_an_earn_gave_once() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            let earned = Rewards::earn(&taylor, "purchase")
                .spend(usd("50.00"))
                .key("order:1")
                .await
                .unwrap()
                .unwrap();
            let events = event::fake();
            let reversed = Rewards::reverse(&taylor, "order:1")
                .for_("refund")
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                (reversed.kind, reversed.points, reversed.balance),
                (EntryKind::Reversed, -50, 0)
            );
            assert_eq!(reversed.reverses, Some(earned.id));
            assert_eq!(reversed.expires_at, earned.expires_at);
            assert_eq!(reversed.reason.as_deref(), Some("refund"));
            assert_eq!(reversed.idempotency_key.as_deref(), Some("reverse:order:1"));

            // Again with its key returns it; with another, nothing is left to take back...
            let again = Rewards::reverse(&taylor, "order:1").await.unwrap().unwrap();
            assert_eq!(again.id, reversed.id);
            let chargeback = Rewards::reverse(&taylor, "order:1")
                .key("chargeback:1")
                .await;
            assert!(chargeback.unwrap().is_none());
            events.assert_dispatched_times::<PointsReversed>(1);
            events.assert_dispatched_where::<PointsReversed>(|event| {
                event.entry.id == reversed.id && event.account.balance == 0
            });

            let unknown = Rewards::reverse(&taylor, "order:2").await.unwrap_err();
            assert_eq!(
                error(&unknown),
                Error::NotEarned {
                    key: "order:2".to_owned()
                }
            );
            assert_eq!(taylor.points().await.unwrap(), 0);

            // An owner who never earned is refused without an account made for them...
            let riley = user("Riley").await;
            let unknown = Rewards::reverse(&riley, "order:1").await.unwrap_err();
            assert!(unknown.is_not_earned());
            assert!(riley.points_account().await.unwrap().is_none());
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refunds_take_back_their_share_and_add_up_to_every_point() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            Rewards::earn(&taylor, "purchase")
                .spend(usd("10.00"))
                .key("order:1")
                .await
                .unwrap();
            let mut taken = Vec::new();
            for (i, refund) in ["3.33", "3.33", "3.34"].into_iter().enumerate() {
                let entry = Rewards::reverse(&taylor, "order:1")
                    .refund(usd(refund))
                    .key(format!("refund:{i}"))
                    .await
                    .unwrap()
                    .unwrap();
                taken.push(-entry.points);
            }
            assert_eq!(taken, [3, 3, 4]);
            let more = Rewards::reverse(&taylor, "order:1")
                .refund(usd("1.00"))
                .key("refund:3")
                .await;
            assert!(more.unwrap().is_none());
            assert!(
                Rewards::reverse(&taylor, "order:1")
                    .await
                    .unwrap()
                    .is_none()
            );
            assert_eq!(taylor.points().await.unwrap(), 0);

            let euros = Rewards::reverse(&taylor, "order:1")
                .refund(Money::of("1.00", "EUR").unwrap())
                .key("refund:4")
                .await
                .unwrap_err();
            assert!(matches!(error(&euros), Error::WrongCurrency { .. }));
            let review = Rewards::earn(&taylor, "review")
                .key("review:1")
                .await
                .unwrap();
            assert!(review.is_some());
            let unspent = Rewards::reverse(&taylor, "review:1")
                .refund(usd("1.00"))
                .await
                .unwrap_err();
            assert!(unspent.is_invalid());

            // A reversal's key is the reversal's own: one order's refund key doesn't pass for a
            // refund of another, which would keep all it earned...
            Rewards::earn(&taylor, "purchase")
                .spend(usd("10.00"))
                .key("order:2")
                .await
                .unwrap();
            let before = taylor.points().await.unwrap();
            let reused = Rewards::reverse(&taylor, "order:2")
                .refund(usd("10.00"))
                .key("refund:0")
                .await
                .unwrap_err();
            assert!(reused.is_invalid());
            assert_eq!(taylor.points().await.unwrap(), before);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refunds_each_too_small_for_a_point_still_add_up_to_every_point() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            Rewards::earn(&taylor, "purchase")
                .spend(usd("10.00"))
                .key("order:1")
                .await
                .unwrap();
            // Twenty refunds of 50 cents, each less than the dollar a point is...
            for i in 0..20 {
                let entry = Rewards::reverse(&taylor, "order:1")
                    .refund(usd("0.50"))
                    .key(format!("refund:{i}"))
                    .await
                    .unwrap()
                    .unwrap();
                assert_eq!(entry.points, -(i % 2), "refund {i}");
            }
            let again = Rewards::reverse(&taylor, "order:1")
                .refund(usd("0.50"))
                .key("refund:0")
                .await;
            assert_eq!(again.unwrap().unwrap().points, 0);
            assert_eq!(ledger(&taylor).await.len(), 21);
            assert_eq!(taylor.points().await.unwrap(), 0);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reversal_past_the_balance_goes_negative_or_forgives_the_rest() {
    let spend = async |taylor: &User| {
        Rewards::earn(taylor, "purchase")
            .spend(usd("50.00"))
            .key("order:1")
            .await
            .unwrap();
        Rewards::deduct(taylor, 40).await.unwrap();
    };

    let cluster = one().await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            spend(&taylor).await;
            let reversed = Rewards::reverse(&taylor, "order:1").await.unwrap().unwrap();
            assert_eq!((reversed.points, reversed.balance), (-50, -40));
            assert_eq!(taylor.points().await.unwrap(), -40);
        })
        .await;

    let cluster = cluster_with(1, |url, _| {
        application(url)
            .with_env("REWARDS_REVERSAL", "up_to_balance")
            .with_providers(|providers| {
                providers.add(program());
            })
    })
    .await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            spend(&taylor).await;
            let reversed = Rewards::reverse(&taylor, "order:1").await.unwrap().unwrap();
            assert_eq!((reversed.points, reversed.balance), (-10, 0));
            assert_eq!(reversed.metadata, serde_json::json!({ "forgiven": 40 }));
            let again = Rewards::reverse(&taylor, "order:1")
                .key("chargeback:1")
                .await;
            assert!(again.unwrap().is_none());
            assert_eq!(taylor.points().await.unwrap(), 0);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_oldest_points_expire_first_and_are_written_off_once() {
    let cluster = cluster_of(1, program()).await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            two_lots(&cluster, &taylor).await;

            // The first lot's 40 left have expired, and can't be spent...
            cluster.travel_to("2027-01-02T00:00:00Z");
            assert_eq!(taylor.points().await.unwrap(), 50);
            let events = event::fake();
            cluster
                .app()
                .command("rewards:expire")
                .await
                .assert_successful();
            cluster
                .app()
                .command("rewards:expire")
                .await
                .assert_successful();
            let entries = ledger(&taylor).await;
            let expired: Vec<_> = entries
                .iter()
                .filter(|entry| entry.kind == EntryKind::Expired)
                .map(|entry| (entry.points, entry.balance))
                .collect();
            assert_eq!(expired, [(-40, 50)]);
            events.assert_dispatched_times::<PointsExpired>(1);
            events.assert_dispatched_where::<PointsExpired>(|event| event.account.balance == 50);

            // Its order can't take back what has expired...
            assert!(
                Rewards::reverse(&taylor, "order:1")
                    .await
                    .unwrap()
                    .is_none()
            );
            assert_eq!(taylor.points().await.unwrap(), 50);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lot_warns_once_before_it_expires_with_the_points_it_takes() {
    let cluster = cluster_of(1, program()).await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            two_lots(&cluster, &taylor).await;
            let jordan = user("Jordan").await;
            cluster.travel_to("2026-01-01T00:00:00Z");
            Rewards::award(&jordan, 30).await.unwrap();
            Rewards::deduct(&jordan, 30).await.unwrap();
            let spent = jordan.points_account().await.unwrap().unwrap();

            let events = event::fake();
            let expire = async || {
                cluster
                    .app()
                    .command("rewards:expire")
                    .await
                    .assert_successful();
            };
            cluster.travel_to("2026-12-20T00:00:00Z");
            expire().await;
            expire().await;
            events.assert_dispatched_times::<PointsExpiringSoon>(1);
            events.assert_dispatched_where::<PointsExpiringSoon>(|soon| {
                soon.points == 40 && soon.expires_at.to_string() == "2027-01-01T00:00:00Z"
            });
            // A lot that's all spent has nothing to warn of...
            events.assert_not_dispatched_where::<PointsExpiringSoon>(|soon| {
                soon.account.id == spent.id
            });

            cluster.travel_to("2027-05-20T00:00:00Z");
            expire().await;
            events.assert_dispatched_times::<PointsExpiringSoon>(2);
            events.assert_dispatched_where::<PointsExpiringSoon>(|soon| {
                soon.points == 50 && soon.expires_at.to_string() == "2027-06-01T00:00:00Z"
            });
            events.assert_dispatched_times::<PointsExpired>(1);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_servers_at_once_earn_no_more_than_the_cap_and_each_key_once() {
    let _turn = RACES.lock().await;
    let cluster = shop(10, "2026-12-11T09:30:00Z").await;
    let taylor = cluster.on(0, async || user("Taylor").await).await;
    // 40 requests: referrals that a cap of 50 has room for five of, and purchases with one of
    // three keys...
    let results = cluster
        .race(40, |i| {
            let taylor = taylor.clone();
            Box::pin(async move {
                let result = if i % 2 == 0 {
                    Rewards::earn(&taylor, "referral").await
                } else {
                    Rewards::earn(&taylor, "purchase")
                        .spend(usd("5.00"))
                        .key(format!("order:{}", i % 3))
                        .await
                };
                (i, result)
            })
        })
        .await;

    let mut keyed = BTreeMap::new();
    let mut referrals = 0;
    for (i, result) in results {
        match result {
            Ok(Some(entry)) if i % 2 == 1 => {
                let first = *keyed
                    .entry(entry.idempotency_key.unwrap())
                    .or_insert(entry.id);
                assert_eq!(entry.id, first, "a key wrote twice");
            }
            Ok(Some(entry)) => {
                assert_eq!(entry.points, 10);
                referrals += 1;
            }
            Err(capped) if i % 2 == 0 => assert!(capped.is_cap_reached(), "{capped}"),
            other => panic!("request {i}: {other:?}"),
        }
    }
    assert_eq!((keyed.len(), referrals), (3, 5));
    cluster
        .on(3, async || {
            assert_eq!(ledger(&taylor).await.len(), 8);
            assert_eq!(taylor.points().await.unwrap(), 50 + 3 * 5);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_servers_at_once_multiply_within_the_cap_and_earn_a_key_once() {
    let _turn = RACES.lock().await;
    let cluster = shop(10, "2026-12-11T09:30:00Z").await;
    let taylor = cluster.on(0, async || user("Taylor").await).await;
    // 20 doubled reviews, which a cap of 25 a day has room for one and a bit of, and one order
    // sent 10 times, doubled or tripled...
    let results = cluster
        .race(30, |i| {
            let taylor = taylor.clone();
            Box::pin(async move {
                let result = if i % 3 == 0 {
                    Rewards::earn(&taylor, "purchase")
                        .spend(usd("10.00"))
                        .multiplier(if i % 2 == 0 { 2.0 } else { 3.0 })
                        .key("order:1")
                        .await
                } else {
                    Rewards::earn(&taylor, "review").multiplier(2.0).await
                };
                (i, result)
            })
        })
        .await;

    let mut reviews = Vec::new();
    let mut orders = BTreeSet::new();
    for (i, result) in results {
        match result {
            Ok(Some(entry)) if i % 3 == 0 => {
                orders.insert((entry.id, entry.points));
            }
            Ok(Some(entry)) => reviews.push(entry.points),
            Err(capped) if i % 3 != 0 => assert!(capped.is_cap_reached(), "{capped}"),
            other => panic!("request {i}: {other:?}"),
        }
    }
    reviews.sort_unstable();
    assert_eq!(reviews, [5, 20]);
    let [(_, order)] = orders.into_iter().collect::<Vec<_>>()[..] else {
        panic!("a key wrote twice");
    };
    assert!(order == 20 || order == 30, "{order}");
    cluster
        .on(3, async || {
            assert_eq!(ledger(&taylor).await.len(), 3);
            assert_eq!(taylor.points().await.unwrap(), 25 + order);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_servers_at_once_take_back_each_refund_once_and_no_more_than_was_earned() {
    let _turn = RACES.lock().await;
    let cluster = shop(10, "2026-12-11T09:30:00Z").await;
    let taylor = cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            Rewards::earn(&taylor, "purchase")
                .spend(usd("100.00"))
                .key("order:1")
                .await
                .unwrap();
            taylor
        })
        .await;
    // Ten refunds of $10, each sent twice, and a chargeback of all of it among them...
    let results = cluster
        .race(21, |i| {
            let taylor = taylor.clone();
            Box::pin(async move {
                let reversal = Rewards::reverse(&taylor, "order:1");
                if i == 20 {
                    reversal.key("chargeback:1").await
                } else {
                    reversal
                        .refund(usd("10.00"))
                        .key(format!("refund:{}", i % 10))
                        .await
                }
            })
        })
        .await;
    for result in results {
        result.unwrap();
    }
    cluster
        .on(3, async || {
            let entries = ledger(&taylor).await;
            let taken: i64 = entries
                .iter()
                .filter(|entry| entry.kind == EntryKind::Reversed)
                .map(|entry| -entry.points)
                .sum();
            assert_eq!(taken, 100);
            assert_eq!(taylor.points().await.unwrap(), 0);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_servers_at_once_write_off_and_warn_of_each_lot_once_while_it_is_spent() {
    let _turn = RACES.lock().await;
    let cluster = shop(10, "2026-12-11T09:30:00Z").await;
    let owners = cluster
        .on(0, async || {
            let mut owners = Vec::new();
            for name in ["Taylor", "Jordan", "Abigail"] {
                let owner = user(name).await;
                two_lots(&cluster, &owner).await;
                owners.push(owner);
            }
            owners
        })
        .await;
    let mut fakes = Vec::new();
    for i in 0..cluster.apps.len() {
        fakes.push(cluster.on(i, async || event::fake()).await);
    }

    // The first lot has expired and the second expires within the warning's 14 days. Six
    // servers run the command, and each owner tries to spend 10 points eight times...
    cluster.travel_to("2027-05-25T00:00:00Z");
    let results = cluster
        .race(30, |i| {
            let owner = owners[i % 3].clone();
            let app = cluster.apps[i % cluster.apps.len()].clone();
            Box::pin(async move {
                if i % 5 == 0 {
                    app.command("rewards:expire").await.assert_successful();
                    return Ok(None);
                }
                Rewards::deduct(&owner, 10).await.map(Some)
            })
        })
        .await;
    let mut spent = 0;
    for result in results {
        match result {
            Ok(Some(_)) => spent += 1,
            Ok(None) => {}
            Err(short) => assert!(short.is_not_enough_points(), "{short}"),
        }
    }
    assert_eq!(spent, 3 * 5);

    cluster
        .on(3, async || {
            for owner in &owners {
                let entries = ledger(owner).await;
                let expired: Vec<_> = entries
                    .iter()
                    .filter(|entry| entry.kind == EntryKind::Expired)
                    .map(|entry| entry.points)
                    .collect();
                assert_eq!(expired, [-40]);
                assert_eq!(owner.points().await.unwrap(), 0);
            }
        })
        .await;
    let expired: usize = fakes
        .iter()
        .map(|fake| fake.dispatched::<PointsExpired>().len())
        .sum();
    assert_eq!(expired, 3);
    let mut warned = BTreeMap::new();
    for soon in fakes
        .iter()
        .flat_map(|fake| fake.dispatched::<PointsExpiringSoon>())
    {
        *warned.entry(soon.account.id).or_insert(0) += 1;
    }
    assert!(warned.values().all(|times| *times == 1), "{warned:?}");
}
