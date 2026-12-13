//! Redemption: the catalog, coupons, held points, fulfilments, and stock that servers at once
//! never oversell.

mod common;

use common::{Cluster, User, cluster, cluster_of, error, user};
use laravel::event;
use laravel_rewards::prelude::*;
use laravel_rewards::{Fulfilment, Fulfils, RedemptionStatus, RewardRedeemed};

/// Hands nothing over now: a parcel, sent later.
struct Parcel;

impl Fulfils for Parcel {
    async fn fulfil(&self, _: &Redemption, _: &Reward) -> laravel::Result<Fulfilment> {
        Ok(Fulfilment::Later)
    }
}

/// Can't hand anything over.
struct Closed;

impl Fulfils for Closed {
    async fn fulfil(&self, _: &Redemption, _: &Reward) -> laravel::Result<Fulfilment> {
        Err(laravel::Error::msg("the warehouse is closed"))
    }
}

async fn one() -> Cluster {
    let cluster = cluster_of(
        1,
        RewardsServiceProvider::new()
            .fulfil("parcel", Parcel)
            .fulfil("closed", Closed),
    )
    .await;
    cluster.travel_to("2026-12-11T09:30:00Z");
    cluster
}

/// A user with `points`.
async fn member(points: i64) -> User {
    let member = user("Taylor").await;
    Rewards::award(&member, points).await.unwrap();
    member
}

async fn stock(reward: &Reward) -> Option<i64> {
    Reward::query().find_or_fail(reward.id).await.unwrap().stock
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_coupon_is_spent_on_handed_over_and_used_once() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let events = event::fake();
            let taylor = member(1_200).await;
            let ten = Money::of_minor(1_000, "USD").unwrap();
            let voucher = Reward::make("$10 off", 500)
                .stock(2)
                .coupon(ten)
                .save()
                .await
                .unwrap();
            assert_eq!(
                (voucher.fulfilment.as_str(), voucher.value(), voucher.active),
                ("coupon", Some(ten), true)
            );

            let redemption = Rewards::redeem(&taylor, &voucher).await.unwrap();
            assert_eq!(redemption.status, RedemptionStatus::Fulfilled);
            assert_eq!(redemption.points, 500);
            assert!(redemption.fulfilled_at.is_some());
            let code = redemption.code.clone().unwrap();
            assert_eq!(code.len(), 9, "{code}");
            assert_eq!(&code[4..5], "-");
            assert!(
                code.chars()
                    .all(|c| c == '-' || (c.is_ascii_alphanumeric() && !"0O1Ilo".contains(c))),
                "{code}"
            );
            assert_eq!(taylor.points().await.unwrap(), 700);
            assert_eq!(stock(&voucher).await, Some(1));
            let spent = taylor.points_history().first().await.unwrap().unwrap();
            assert_eq!(
                (spent.kind, spent.points, spent.reason.as_deref()),
                (EntryKind::Redeemed, -500, Some("$10 off"))
            );
            assert_eq!(
                spent.metadata,
                serde_json::json!({ "reward": voucher.id, "redemption": redemption.id })
            );
            events.assert_dispatched_where::<RewardRedeemed>(|redeemed| {
                redeemed.account.balance == 700
                    && redeemed.redemption.id == redemption.id
                    && redeemed.reward.id == voucher.id
            });

            let used = Rewards::use_coupon(&code).await.unwrap();
            assert_eq!(used.id, redemption.id);
            assert!(used.used_at.is_some());
            for _ in 0..2 {
                let again = Rewards::use_coupon(&code).await.unwrap_err();
                assert!(again.is_coupon_used(), "{again}");
            }
            let unknown = Rewards::use_coupon("NOPE-NOPE").await.unwrap_err();
            assert!(unknown.is_unknown_coupon(), "{unknown}");

            // Credit is handed over at once, with no code: the app's listener credits its value...
            let five = Money::of_minor(500, "USD").unwrap();
            let credit = Reward::make("$5 credit", 200).credit(five).await.unwrap();
            let credited = Rewards::redeem(&taylor, &credit).await.unwrap();
            assert_eq!(
                (credited.status, credited.code, credit.value()),
                (RedemptionStatus::Fulfilled, None, Some(five))
            );
            events.assert_dispatched_times::<RewardRedeemed>(2);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_cant_be_had_changes_nothing() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let events = event::fake();
            let taylor = member(400).await;
            let tote = Reward::make("Summer tote", 100).inactive().await.unwrap();
            let gone = Reward::make("Last mug", 100).stock(0).await.unwrap();
            let pricey = Reward::make("Bike", 500).stock(3).await.unwrap();
            let mystery = Reward::make("Mystery", 100)
                .fulfilled_by("mystery")
                .stock(3)
                .await
                .unwrap();

            let inactive = Rewards::redeem(&taylor, &tote).await.unwrap_err();
            assert!(inactive.is_reward_inactive(), "{inactive}");
            let out = Rewards::redeem(&taylor, &gone).await.unwrap_err();
            assert!(out.is_out_of_stock(), "{out}");
            let short = Rewards::redeem(&taylor, &pricey).await.unwrap_err();
            assert!(short.is_not_enough_points(), "{short}");
            let unknown = Rewards::redeem(&taylor, &mystery).await.unwrap_err();
            assert!(
                error(&unknown)
                    .to_string()
                    .contains(r#".fulfil("mystery", ..)"#),
                "{unknown}"
            );

            assert_eq!(taylor.points().await.unwrap(), 400);
            assert_eq!(stock(&pricey).await, Some(3));
            assert_eq!(stock(&mystery).await, Some(3));
            assert_eq!(Redemption::query().count().await.unwrap(), 0);
            assert_eq!(taylor.points_history().count().await.unwrap(), 1);
            events.assert_not_dispatched::<RewardRedeemed>();

            for refused in [
                Reward::make("Debt", -1).await.unwrap_err(),
                Reward::make("Antimatter", 10).stock(-1).await.unwrap_err(),
            ] {
                assert!(
                    matches!(error(&refused), Error::Invalid { .. }),
                    "{refused}"
                );
            }
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_redeems_once() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let events = event::fake();
            let taylor = member(1_000).await;
            let coffee = Reward::make("Free coffee", 300).stock(10).await.unwrap();
            let first = Rewards::redeem(&taylor, &coffee)
                .key("order:1042")
                .await
                .unwrap();
            let again = Rewards::redeem(&taylor, &coffee)
                .key("order:1042")
                .await
                .unwrap();
            assert_eq!((again.id, again.code), (first.id, first.code));
            assert_eq!(taylor.points().await.unwrap(), 700);
            assert_eq!(stock(&coffee).await, Some(9));
            events.assert_dispatched_times::<RewardRedeemed>(1);

            Rewards::award(&taylor, 5).key("survey").await.unwrap();
            let misused = Rewards::redeem(&taylor, &coffee)
                .key("survey")
                .await
                .unwrap_err();
            assert!(
                matches!(error(&misused), Error::Invalid { .. }),
                "{misused}"
            );
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_key_returns_only_a_redemption_the_owner_made_with_it() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let (taylor, abigail) = (member(1_000).await, member(1_000).await);
            let coffee = Reward::make("Free coffee", 300).await.unwrap();
            let hers = Rewards::redeem(&abigail, &coffee).await.unwrap();

            // Points whose metadata, from a request, names her redemption...
            Rewards::award(&taylor, 1)
                .metadata(serde_json::json!({ "redemption": hers.id }))
                .key("survey")
                .await
                .unwrap();
            let refused = Rewards::redeem(&taylor, &coffee)
                .key("survey")
                .await
                .unwrap_err();
            assert!(
                matches!(error(&refused), Error::Invalid { .. }),
                "{refused}"
            );
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reward_whose_cost_was_made_negative_cant_be_redeemed() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let taylor = member(100).await;
            let coffee = Reward::make("Free coffee", 300).await.unwrap();
            Reward::query()
                .filter(Reward::id.eq(coffee.id))
                .update()
                .cost(-500)
                .await
                .unwrap();
            let refused = Rewards::redeem(&taylor, &coffee).await.unwrap_err();
            assert!(
                matches!(error(&refused), Error::Invalid { .. }),
                "{refused}"
            );
            assert_eq!(taylor.points().await.unwrap(), 100);
            assert_eq!(Redemption::query().count().await.unwrap(), 0);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_fulfilment_holds_the_points_until_its_fulfilled_or_released() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let events = event::fake();
            let taylor = member(1_000).await;
            let mug = Reward::make("Mug", 400)
                .fulfilled_by("parcel")
                .stock(5)
                .await
                .unwrap();

            let held = Rewards::redeem(&taylor, &mug).await.unwrap();
            assert_eq!(
                (held.status, held.code.as_deref()),
                (RedemptionStatus::Held, None)
            );
            assert_eq!(taylor.points().await.unwrap(), 600);
            events.assert_not_dispatched::<RewardRedeemed>();

            let sent = Rewards::fulfil(&held).await.unwrap();
            assert_eq!(sent.status, RedemptionStatus::Fulfilled);
            assert!(sent.fulfilled_at.is_some());
            events.assert_dispatched_where::<RewardRedeemed>(|redeemed| {
                redeemed.redemption.id == held.id && redeemed.account.balance == 600
            });
            for refused in [
                Rewards::fulfil(&held).await.unwrap_err(),
                Rewards::release(&held).await.unwrap_err(),
            ] {
                assert!(refused.is_already_fulfilled(), "{refused}");
            }

            // Released: the points come back, to expire as earned ones do, and so does the stock...
            let other = Rewards::redeem(&taylor, &mug).await.unwrap();
            assert_eq!(stock(&mug).await, Some(3));
            let released = Rewards::release(&other).await.unwrap();
            assert_eq!(released.status, RedemptionStatus::Released);
            assert!(released.released_at.is_some());
            assert_eq!(taylor.points().await.unwrap(), 600);
            assert_eq!(stock(&mug).await, Some(4));
            let back = taylor.points_history().first().await.unwrap().unwrap();
            assert_eq!(
                (back.kind, back.points, back.reason.as_deref()),
                (EntryKind::Released, 400, Some("Mug"))
            );
            assert_eq!(
                back.expires_at.map(|at| at.to_string()).as_deref(),
                Some("2027-12-11T09:30:00Z")
            );
            for refused in [
                Rewards::release(&other).await.unwrap_err(),
                Rewards::fulfil(&other).await.unwrap_err(),
            ] {
                assert!(refused.is_already_released(), "{refused}");
            }
            events.assert_dispatched_times::<RewardRedeemed>(1);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fulfilment_that_fails_gives_the_points_and_the_stock_back() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let events = event::fake();
            let taylor = member(1_000).await;
            let unlimited = Reward::make("Gift card", 300)
                .fulfilled_by("closed")
                .await
                .unwrap();
            let limited = Reward::make("Hoodie", 300)
                .fulfilled_by("closed")
                .stock(1)
                .await
                .unwrap();
            for reward in [&unlimited, &limited] {
                let closed = Rewards::redeem(&taylor, reward).await.unwrap_err();
                assert!(
                    closed.to_string().contains("warehouse is closed"),
                    "{closed}"
                );
            }

            assert_eq!(taylor.points().await.unwrap(), 1_000);
            assert_eq!(stock(&unlimited).await, None);
            assert_eq!(stock(&limited).await, Some(1));
            let redemptions = Redemption::query().get().await.unwrap();
            assert_eq!(redemptions.len(), 2);
            assert!(
                redemptions
                    .iter()
                    .all(|redemption| redemption.status == RedemptionStatus::Released)
            );
            events.assert_not_dispatched::<RewardRedeemed>();
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_servers_at_once_never_oversell_or_spend_below_zero_or_use_a_coupon_twice() {
    let cluster = cluster(10).await;
    let (coffee, members, taylor) = cluster
        .on(0, async || {
            let coffee = Reward::make("Free coffee", 500).stock(5).await.unwrap();
            let mut members = Vec::new();
            for _ in 0..30 {
                members.push(member(500).await);
            }
            (coffee, members, member(1_000).await)
        })
        .await;

    // Thirty members after the last five coffees, and one member redeeming an unlimited reward
    // ten times with points for three, all at once...
    let snack = cluster
        .on(0, async || Reward::make("Snack", 300).await.unwrap())
        .await;
    let results = cluster
        .race(40, |i| {
            let (coffee, snack) = (coffee.clone(), snack.clone());
            let (member, taylor) = (members.get(i).cloned(), taylor.clone());
            Box::pin(async move {
                match member {
                    Some(member) => Rewards::redeem(&member, &coffee).await,
                    None => Rewards::redeem(&taylor, &snack).await,
                }
            })
        })
        .await;
    let (mut coffees, mut snacks) = (0, 0);
    for (i, result) in results.into_iter().enumerate() {
        match result {
            Ok(_) if i < 30 => coffees += 1,
            Ok(_) => snacks += 1,
            Err(out) if i < 30 => assert!(out.is_out_of_stock(), "{out}"),
            Err(short) => assert!(short.is_not_enough_points(), "{short}"),
        }
    }
    assert_eq!((coffees, snacks), (5, 3));

    let code = cluster
        .on(4, async || {
            assert_eq!(stock(&coffee).await, Some(0));
            let mut spent = 0;
            for member in &members {
                let points = member.points().await.unwrap();
                assert!(points == 0 || points == 500, "{points}");
                spent += usize::from(points == 0);
            }
            assert_eq!(spent, 5, "a coffee for each member who paid");
            assert_eq!(taylor.points().await.unwrap(), 100);
            let codes = Redemption::query()
                .filter(Redemption::reward_id.eq(coffee.id))
                .get()
                .await
                .unwrap();
            assert_eq!(codes.len(), 5);
            codes[0].code.clone().unwrap()
        })
        .await;

    // Twenty tills scanning one coupon at once...
    let used = cluster
        .race(20, |_| {
            let code = code.clone();
            Box::pin(async move { Rewards::use_coupon(&code).await })
        })
        .await;
    let mut once = 0;
    for result in used {
        match result {
            Ok(_) => once += 1,
            Err(used) => assert!(used.is_coupon_used(), "{used}"),
        }
    }
    assert_eq!(once, 1);
}
