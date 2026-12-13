//! Organizations: each runs a program of its own, and none reaches another's points, rewards,
//! coupons or redemptions.

#![cfg(feature = "organization")]

mod common;

use common::{Cluster, cluster_of, user};
use laravel::model::ModelNotFound;
use laravel_organization::Organization;
use laravel_rewards::prelude::*;
use laravel_rewards::{Fulfilment, Fulfils, RedemptionStatus};

/// Hands nothing over now: a parcel, sent later.
struct Parcel;

impl Fulfils for Parcel {
    async fn fulfil(&self, _: &Redemption, _: &Reward) -> laravel::Result<Fulfilment> {
        Ok(Fulfilment::Later)
    }
}

/// The organization with `id`, as a request that identified it holds it.
fn organization(id: i64, name: &str) -> Organization {
    serde_json::from_value(serde_json::json!({
        "id": id,
        "owner_id": 1,
        "name": name,
        "slug": name.to_lowercase(),
        "personal": false,
        "settings": {},
        "deleted_at": null,
        "suspended_at": null,
        "created_at": "2026-12-11T09:30:00Z",
        "updated_at": "2026-12-11T09:30:00Z",
    }))
    .unwrap()
}

async fn two() -> Cluster {
    let cluster = cluster_of(2, RewardsServiceProvider::new().fulfil("parcel", Parcel)).await;
    cluster.travel_to("2026-12-11T09:30:00Z");
    cluster
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_organization_cant_redeem_use_fulfil_or_release_anothers() {
    let cluster = two().await;
    let (acme, globex) = (organization(1, "Acme"), organization(2, "Globex"));
    let (taylor, coffee, code, parcel) = cluster
        .on(0, async || {
            acme.make_current();
            let taylor = user("Taylor").await;
            Rewards::award(&taylor, 1_000).await.unwrap();
            let coffee = Reward::make("Free coffee", 300).await.unwrap();
            let mug = Reward::make("Mug", 400)
                .fulfilled_by("parcel")
                .await
                .unwrap();
            let code = Rewards::redeem(&taylor, &coffee).await.unwrap().code;
            let parcel = Rewards::redeem(&taylor, &mug).await.unwrap();
            (taylor, coffee, code.unwrap(), parcel)
        })
        .await;

    cluster
        .on(1, async || {
            globex.make_current();
            assert_eq!(taylor.points().await.unwrap(), 0);
            Rewards::award(&taylor, 1_000).await.unwrap();
            let inactive = Rewards::redeem(&taylor, &coffee).await.unwrap_err();
            assert!(inactive.is_reward_inactive(), "{inactive}");
            let unknown = Rewards::use_coupon(&code).await.unwrap_err();
            assert!(unknown.is_unknown_coupon(), "{unknown}");
            for refused in [
                Rewards::release(&parcel).await.unwrap_err(),
                Rewards::fulfil(&parcel).await.unwrap_err(),
            ] {
                assert!(
                    refused.downcast_ref::<ModelNotFound>().is_some(),
                    "{refused}"
                );
            }
            assert_eq!(taylor.points().await.unwrap(), 1_000);
        })
        .await;

    cluster
        .on(1, async || {
            acme.make_current();
            let held = Redemption::query().find_or_fail(parcel.id).await.unwrap();
            assert_eq!(held.status, RedemptionStatus::Held);
            assert_eq!(taylor.points().await.unwrap(), 300);
            Rewards::use_coupon(&code).await.unwrap();
            let sent = Rewards::fulfil(&parcel).await.unwrap();
            assert_eq!(sent.status, RedemptionStatus::Fulfilled);
        })
        .await;
}
