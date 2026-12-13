//! Ten servers at once on one account and one reward's stock: awarding, spending, redeeming and
//! expiring, with a balance that never goes below zero, a stock that never oversells, and a
//! ledger that adds up to the balance.

mod common;

use common::{cluster, user};
use laravel::testing::MakesConsoleRequests;
use laravel_rewards::prelude::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_servers_award_spend_redeem_and_expire_one_account_at_once() {
    let cluster = cluster(10).await;

    // 1,000 points that expire on 2026-12-01, 500 that expire on 2027-06-01, and three mugs...
    cluster.travel_to("2025-12-01T00:00:00Z");
    let taylor = cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            Rewards::award(&taylor, 1_000).await.unwrap();
            taylor
        })
        .await;
    cluster.travel_to("2026-06-01T00:00:00Z");
    let mug = cluster
        .on(0, async || {
            Rewards::award(&taylor, 500).await.unwrap();
            Reward::make("Mug", 100).stock(3).await.unwrap()
        })
        .await;

    // The first lot has expired. Twenty awards of 10, ten deductions of 100, ten redemptions of a
    // 100-point mug, and five runs of `rewards:expire`, spread over the servers, all at once...
    cluster.travel_to("2026-12-11T09:30:00Z");
    let results = cluster
        .race(45, |i| {
            let (taylor, mug) = (taylor.clone(), mug.clone());
            let app = cluster.apps[i % cluster.apps.len()].clone();
            Box::pin(async move {
                match i % 9 {
                    0..4 => Rewards::award(&taylor, 10).await.map(drop),
                    4 | 5 => Rewards::deduct(&taylor, 100).await.map(drop),
                    6 | 7 => Rewards::redeem(&taylor, &mug).await.map(drop),
                    _ => {
                        app.command("rewards:expire").await.assert_successful();
                        Ok(())
                    }
                }
            })
        })
        .await;
    let (mut deducted, mut redeemed) = (0, 0);
    for (i, result) in results.into_iter().enumerate() {
        match (i % 9, result) {
            (0..4 | 8, result) => result.unwrap(),
            (4 | 5, Ok(())) => deducted += 1,
            (4 | 5, Err(short)) => assert!(short.is_not_enough_points(), "{short}"),
            (_, Ok(())) => redeemed += 1,
            (_, Err(refused)) => assert!(
                refused.is_not_enough_points() || refused.is_out_of_stock(),
                "{refused}"
            ),
        }
    }
    // 700 points can be spent, 100 at a time, and ten deductions alone ask for 1,000. A refusal
    // leaves under 100, so at least five spends went through...
    let spent = deducted + redeemed;
    assert!((5..=7).contains(&spent), "{deducted} + {redeemed}");
    assert!(redeemed <= 3, "{redeemed} mugs");

    cluster
        .on(7, async || {
            // Oldest first, each entry's balance follows from the one before it, and none is
            // below zero...
            let mut entries = taylor.points_history().get().await.unwrap();
            entries.reverse();
            let mut balance = 0;
            for entry in &entries {
                balance += entry.points;
                assert_eq!(entry.balance, balance, "entry {} lost an update", entry.id);
                assert!(balance >= 0, "entry {} went below zero", entry.id);
            }
            let account = taylor.points_account().await.unwrap().unwrap();
            assert_eq!(account.balance, balance);
            assert_eq!(taylor.points().await.unwrap(), balance);
            assert_eq!(balance, 700 - 100 * spent as i64);

            // An entry for each request that went through, and the first lot written off once...
            let count = |kind| entries.iter().filter(|entry| entry.kind == kind).count();
            assert_eq!(
                (
                    count(EntryKind::Earned),
                    count(EntryKind::Spent),
                    count(EntryKind::Redeemed)
                ),
                (22, deducted, redeemed)
            );
            let expired: Vec<_> = entries
                .iter()
                .filter(|entry| entry.kind == EntryKind::Expired)
                .map(|entry| entry.points)
                .collect();
            assert_eq!(expired, [-1_000]);
            assert_eq!(entries.len(), 23 + spent);

            // One mug taken for each redemption, and each one handed over...
            let left = Reward::query().find_or_fail(mug.id).await.unwrap().stock;
            assert_eq!(left, Some(3 - redeemed as i64));
            let redemptions = Redemption::query().get().await.unwrap();
            assert_eq!(redemptions.len(), redeemed);
            assert!(
                redemptions
                    .iter()
                    .all(|redemption| redemption.status == RedemptionStatus::Fulfilled)
            );
        })
        .await;
}
