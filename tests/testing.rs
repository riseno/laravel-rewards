//! `laravel_rewards::testing`: assertions that read the ledger, so they hold under an event fake.

mod common;

use common::{Cluster, User, cluster_of, user};
use laravel::event;
use laravel_rewards::prelude::*;
use laravel_rewards::testing::{
    assert_awarded, assert_awarded_for, assert_balance, assert_not_awarded, assert_redeemed,
};

/// Hands nothing over now, so the points stay held.
struct Parcel;

impl Fulfils for Parcel {
    async fn fulfil(&self, _: &Redemption, _: &Reward) -> laravel::Result<Fulfilment> {
        Ok(Fulfilment::Later)
    }
}

async fn one() -> Cluster {
    cluster_of(1, RewardsServiceProvider::new().fulfil("parcel", Parcel)).await
}

/// A user awarded 50 points for signing up.
async fn signed_up() -> User {
    let taylor = user("Taylor").await;
    Rewards::award(&taylor, 50).for_("signup").await.unwrap();
    taylor
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn awards_and_the_balance_hold_under_an_event_fake() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let _events = event::fake();
            assert_not_awarded(&user("Jordan").await).await;

            let taylor = signed_up().await;
            Rewards::award(&taylor, 30).await.unwrap();
            Rewards::deduct(&taylor, 20).await.unwrap();
            assert_awarded(&taylor, 50).await;
            assert_awarded(&taylor, 30).await;
            assert_awarded_for(&taylor, "signup").await;
            assert_balance(&taylor, 60).await;
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_held_or_handed_over_redemption_is_redeemed() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let _events = event::fake();
            let taylor = signed_up().await;
            let coffee = Reward::make("Coffee", 10).save().await.unwrap();
            let mug = Reward::make("Mug", 20)
                .fulfilled_by("parcel")
                .save()
                .await
                .unwrap();
            Rewards::redeem(&taylor, &coffee).await.unwrap();
            Rewards::redeem(&taylor, &mug).await.unwrap();
            assert_redeemed(&taylor, &coffee).await;
            assert_redeemed(&taylor, &mug).await;
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[should_panic(
    expected = r#"expected an award of 40 points, but the awards were [(50, Some("signup"))]"#
)]
async fn assert_awarded_shows_the_awards_when_it_fails() {
    let cluster = one().await;
    cluster
        .on(0, async || assert_awarded(&signed_up().await, 40).await)
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[should_panic(expected = r#"expected a redemption of "Mug" that wasn't released"#)]
async fn a_released_redemption_is_not_redeemed() {
    let cluster = one().await;
    cluster
        .on(0, async || {
            let taylor = signed_up().await;
            let mug = Reward::make("Mug", 20)
                .fulfilled_by("parcel")
                .save()
                .await
                .unwrap();
            let held = Rewards::redeem(&taylor, &mug).await.unwrap();
            Rewards::release(&held).await.unwrap();
            assert_redeemed(&taylor, &mug).await;
        })
        .await;
}
