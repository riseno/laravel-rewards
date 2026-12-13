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
            // Another organization's reward and redemptions aren't found, as deleted ones aren't...
            let missing = |error: &laravel::Error| error.downcast_ref::<ModelNotFound>().cloned();
            let reward = Rewards::redeem(&taylor, &coffee).await.unwrap_err();
            assert_eq!(
                missing(&reward),
                Some(ModelNotFound {
                    model: "Reward",
                    key: Some(coffee.id.to_string())
                })
            );
            let unknown = Rewards::use_coupon(&code).await.unwrap_err();
            assert!(unknown.is_unknown_coupon(), "{unknown}");
            for refused in [
                Rewards::release(&parcel).await.unwrap_err(),
                Rewards::fulfil(&parcel).await.unwrap_err(),
            ] {
                assert_eq!(
                    missing(&refused),
                    Some(ModelNotFound {
                        model: "Redemption",
                        key: Some(parcel.id.to_string())
                    })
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_catalog_is_the_current_organizations_active_rewards() {
    let cluster = two().await;
    let (acme, globex) = (organization(1, "Acme"), organization(2, "Globex"));
    let names = async || {
        let catalog = Reward::catalog().oldest(Reward::id).get().await.unwrap();
        catalog
            .into_iter()
            .map(|reward| reward.name)
            .collect::<Vec<_>>()
    };
    cluster
        .on(0, async || {
            acme.make_current();
            Reward::make("Free coffee", 300).await.unwrap();
            Reward::make("Old mug", 400).inactive().await.unwrap();
            globex.make_current();
            Reward::make("Free bagel", 200).await.unwrap();
        })
        .await;

    cluster
        .on(1, async || {
            acme.make_current();
            assert_eq!(names().await, ["Free coffee"]);
            globex.make_current();
            assert_eq!(names().await, ["Free bagel"]);
        })
        .await;
}
