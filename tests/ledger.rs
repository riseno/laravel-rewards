//! The ledger: award, deduct, the balance and the history, keys, and servers at once.

mod common;

use std::collections::BTreeMap;

use common::{Cluster, User, cluster, error, user};
use laravel::db;
use laravel::event;
use laravel::testing::prelude::*;
use laravel_rewards::prelude::*;
use laravel_rewards::{PointsEarned, PointsSpent};

async fn one() -> Cluster {
    let cluster = cluster(1).await;
    cluster.travel_to("2026-12-11T09:30:00Z");
    cluster
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn awards_and_deductions_move_the_balance_with_an_entry_each() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let events = event::fake();
            let taylor = user("Taylor").await;
            assert_eq!(taylor.points().await.unwrap(), 0);
            assert!(taylor.points_account().await.unwrap().is_none());

            let signup = Rewards::award(&taylor, 50).for_("signup").await.unwrap();
            Rewards::award(&taylor, 30)
                .metadata(serde_json::json!({ "survey": 7 }))
                .await
                .unwrap();
            Rewards::deduct(&taylor, 20).for_("donation").await.unwrap();

            assert_eq!(taylor.points().await.unwrap(), 60);
            let account = taylor.points_account().await.unwrap().unwrap();
            assert_eq!(account.balance, 60);
            assert_eq!(
                account.owner::<User>().await.unwrap().unwrap().id,
                taylor.id
            );
            // A year after it was earned, by default...
            assert_eq!(
                signup.expires_at.map(|at| at.to_string()).as_deref(),
                Some("2027-12-11T09:30:00Z")
            );

            let history = taylor.points_history().get().await.unwrap();
            let rows: Vec<_> = history
                .iter()
                .map(|entry| {
                    (
                        entry.kind,
                        entry.points,
                        entry.balance,
                        entry.reason.as_deref(),
                    )
                })
                .collect();
            assert_eq!(
                rows,
                [
                    (EntryKind::Spent, -20, 60, Some("donation")),
                    (EntryKind::Earned, 30, 80, None),
                    (EntryKind::Earned, 50, 50, Some("signup")),
                ]
            );
            assert_eq!(history[1].metadata, serde_json::json!({ "survey": 7 }));
            assert_eq!(history[0].expires_at, None);
            let earned = taylor
                .points_history()
                .filter(LedgerEntry::kind.eq(EntryKind::Earned))
                .get()
                .await
                .unwrap();
            assert_eq!(earned.len(), 2);

            events.assert_dispatched_times::<PointsEarned>(2);
            events.assert_dispatched_where::<PointsSpent>(|spent| {
                spent.entry.points == -20 && spent.account.balance == 60
            });
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_makes_it_once_and_returns_the_first_entry() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            let first = Rewards::award(&taylor, 50).key("signup").await.unwrap();
            let events = event::fake();
            let again = Rewards::award(&taylor, 50).key("signup").await.unwrap();
            assert_eq!(again.id, first.id);
            events.assert_nothing_dispatched();

            Rewards::deduct(&taylor, 10).key("raffle:1").await.unwrap();
            Rewards::deduct(&taylor, 10).key("raffle:1").await.unwrap();
            assert_eq!(taylor.points().await.unwrap(), 40);
            assert_eq!(taylor.points_history().get().await.unwrap().len(), 2);

            // Keys are the account's own: another owner can use the same one...
            let jordan = user("Jordan").await;
            Rewards::award(&jordan, 5).key("signup").await.unwrap();
            assert_eq!(jordan.points().await.unwrap(), 5);

            // ...but a key one kind of change used is refused for another, as a deduction that
            // returned the award would pass for points spent...
            assert!(
                Rewards::deduct(&taylor, 40)
                    .key("signup")
                    .await
                    .unwrap_err()
                    .is_invalid()
            );
            assert!(
                Rewards::award(&taylor, 10)
                    .key("raffle:1")
                    .await
                    .unwrap_err()
                    .is_invalid()
            );
            assert!(
                Rewards::reverse(&taylor, "signup")
                    .key("signup")
                    .await
                    .unwrap_err()
                    .is_invalid()
            );
            assert_eq!(taylor.points().await.unwrap(), 40);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_deduction_past_the_balance_and_points_that_arent_positive_change_nothing() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            let short = Rewards::deduct(&taylor, 5).await.unwrap_err();
            assert_eq!(
                error(&short),
                Error::NotEnoughPoints {
                    balance: 0,
                    needed: 5
                }
            );
            assert!(short.is_not_enough_points());

            Rewards::award(&taylor, 10).await.unwrap();
            let short = Rewards::deduct(&taylor, 11).await.unwrap_err();
            assert_eq!(
                error(&short),
                Error::NotEnoughPoints {
                    balance: 10,
                    needed: 11
                }
            );
            for refused in [Rewards::award(&taylor, 0), Rewards::deduct(&taylor, -3)] {
                assert!(
                    error(&refused.await.unwrap_err())
                        .to_string()
                        .contains("give a positive number")
                );
            }
            assert_eq!(taylor.points().await.unwrap(), 10);
            assert_eq!(taylor.points_history().get().await.unwrap().len(), 1);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_ledger_is_append_only_and_rolls_back_with_the_application() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            // The application's transaction fails after the first award: the account it made
            // goes with it...
            let failed = db::transaction(async |_| {
                Rewards::award(&taylor, 50).await?;
                Err::<(), _>(laravel::Error::msg("the order failed"))
            })
            .await;
            assert!(failed.is_err());
            assert!(taylor.points_account().await.unwrap().is_none());

            let entry = Rewards::award(&taylor, 50).await.unwrap();
            let changed = entry.clone().update().points(500).await.unwrap_err();
            assert!(error(&changed).to_string().contains("append-only"));
            let deleted = entry.delete().await.unwrap_err();
            assert!(error(&deleted).to_string().contains("Rewards::reverse()"));
            assert_eq!(taylor.points().await.unwrap(), 50);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_servers_at_once_lose_no_point_spend_none_twice_and_never_go_below_zero() {
    let cluster = cluster(10).await;
    let taylor = cluster.on(0, async || user("Taylor").await).await;
    // 200 requests for one new owner, on ten servers at once: awards, a fifth of them with one
    // of five keys a retried webhook repeats, and deductions that the balance may not cover...
    let results = cluster
        .race(200, |i| {
            let taylor = taylor.clone();
            Box::pin(async move {
                let result = match i % 4 {
                    0 => {
                        Rewards::award(&taylor, 10)
                            .key(format!("webhook:{}", i % 5))
                            .await
                    }
                    1 | 2 => Rewards::award(&taylor, 3).await,
                    _ => Rewards::deduct(&taylor, 8).await,
                };
                (i, result)
            })
        })
        .await;

    let mut keyed = BTreeMap::new();
    let mut spent = 0;
    for (i, result) in results {
        match result {
            Ok(entry) if i % 4 == 0 => {
                let first = *keyed
                    .entry(entry.idempotency_key.unwrap())
                    .or_insert(entry.id);
                assert_eq!(entry.id, first, "a key wrote twice");
            }
            Ok(_) if i % 4 == 3 => spent += 1,
            Ok(_) => {}
            Err(short) if i % 4 == 3 => assert!(short.is_not_enough_points(), "{short}"),
            Err(error) => panic!("request {i} failed: {error}"),
        }
    }
    assert_eq!(keyed.len(), 5);

    cluster
        .on(3, async || {
            let accounts = PointsAccount::query()
                .filter(PointsAccount::owner_id.eq(taylor.id.to_string()))
                .get()
                .await
                .unwrap();
            assert_eq!(
                accounts.len(),
                1,
                "one account, however many servers made it"
            );
            let mut entries = taylor.points_history().get().await.unwrap();
            entries.reverse();
            // Each entry's balance is the one before it plus its points, and never below zero...
            let mut balance = 0;
            for entry in &entries {
                balance += entry.points;
                assert_eq!(entry.balance, balance, "entry {} lost an update", entry.id);
                assert!(balance >= 0, "entry {} went below zero", entry.id);
            }
            let spends = entries
                .iter()
                .filter(|entry| entry.kind == EntryKind::Spent)
                .count();
            assert_eq!(spends, spent);
            assert_eq!(entries.len(), 5 + 100 + spent);
            assert_eq!(
                balance,
                5 * 10 + 100 * 3 - 8 * i64::try_from(spent).unwrap()
            );
            assert_eq!(accounts[0].balance, balance);
            assert_eq!(taylor.points().await.unwrap(), balance);
        })
        .await;
}

/// A database from 0.2, with an integer owner and an entry and a redemption without an
/// organization, migrates to text owners and each row in its account's organization.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_database_from_0_2_keeps_its_owners_and_gives_each_row_its_accounts_organization() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let connection = db::default_connection().unwrap();
            connection
                .schema()
                .alter("rewards_accounts", |table| {
                    table
                        .big_integer("owner_id")
                        .change()
                        .using(db::raw!("owner_id::bigint"));
                })
                .await
                .unwrap();
            for name in ["rewards_entries", "rewards_redemptions"] {
                connection
                    .schema()
                    .alter(name, |table| {
                        table.drop_column("organization_id");
                    })
                    .await
                    .unwrap();
            }
            db::table("migrations")
                .filter(db::col("migration").eq("0001_01_04_000002_key_and_scope_rewards_tables"))
                .delete()
                .await
                .unwrap();
            let now = laravel::now().timestamp();
            let account = db::table("rewards_accounts")
                .insert_get_id(
                    db::values! { owner_type: "users", owner_id: 42_i64, organization_id: 7_i64, balance: 30_i64, created_at: now, updated_at: now },
                    "id",
                )
                .await
                .unwrap();
            db::table("rewards_entries")
                .insert(db::values! { account_id: account, kind: "earned", points: 30_i64, balance: 30_i64, metadata: serde_json::json!({}), created_at: now })
                .await
                .unwrap();
            let reward = db::table("rewards_rewards")
                .insert_get_id(
                    db::values! { organization_id: 7_i64, name: "Mug", cost: 20_i64, fulfilment: "coupon", active: true, created_at: now, updated_at: now },
                    "id",
                )
                .await
                .unwrap();
            db::table("rewards_redemptions")
                .insert(db::values! { account_id: account, reward_id: reward, points: 20_i64, status: "held", created_at: now, updated_at: now })
                .await
                .unwrap();
        })
        .await;

    cluster
        .app()
        .command("migrate --force")
        .await
        .assert_successful();

    cluster
        .on(0, async || {
            let account = PointsAccount::query().first().await.unwrap().unwrap();
            assert_eq!(
                (account.owner_id.as_str(), account.organization_id),
                ("42", 7)
            );
            let entry = LedgerEntry::query().first().await.unwrap().unwrap();
            let redemption = Redemption::query().first().await.unwrap().unwrap();
            assert_eq!((entry.organization_id, redemption.organization_id), (7, 7));
        })
        .await;
}
