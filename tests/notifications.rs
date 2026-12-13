//! `.notify::<User>()`: a mail for points about to expire and for each new tier, once each, on
//! servers at once.

mod common;

use common::{Cluster, User, cluster_of, user};
use laravel::mail::{self, Address, MailFake};
use laravel::model::create;
use laravel::notification::ReceivesMail;
use laravel::testing::MakesConsoleRequests;
use laravel_rewards::prelude::*;
use laravel_rewards::{PointsExpiringMail, TierChangedMail};

/// No address for a user without an email, so the mail has nowhere to go.
impl ReceivesMail for User {
    fn mail_address(&self) -> Option<Address> {
        (!self.email.is_empty()).then(|| Address::new(&self.email).with_name(&self.name))
    }
}

/// `n` servers that mail the users, with silver at 1,000 points.
async fn servers(n: usize) -> Cluster {
    cluster_of(
        n,
        RewardsServiceProvider::new()
            .tier(Tier::new("silver", 1_000))
            .notify::<User>(),
    )
    .await
}

/// A mail fake on every server, as each records only what it sent itself.
async fn fakes(cluster: &Cluster) -> Vec<MailFake> {
    let mut fakes = Vec::new();
    for i in 0..cluster.apps.len() {
        fakes.push(cluster.on(i, async || mail::fake()).await);
    }
    fakes
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_new_tier_is_mailed_to_the_owner() {
    let cluster = servers(1).await;
    cluster
        .on(0, async || {
            let fake = mail::fake();
            let taylor = user("Taylor").await;
            Rewards::award(&taylor, 600).await.unwrap();
            fake.assert_nothing_sent();

            Rewards::award(&taylor, 400).await.unwrap();
            fake.assert_queued_times::<TierChangedMail>(1);
            fake.assert_queued_where::<TierChangedMail>(|queued| {
                let mail = queued.mailable();
                queued.has_to(&taylor.email)
                    && (mail.from.as_deref(), mail.to.as_deref()) == (None, Some("silver"))
                    && queued.subject() == "Your rewards tier has changed"
                    && queued
                        .html()
                        .is_some_and(|html| html.contains("now silver"))
            });
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn points_about_to_expire_are_mailed_once() {
    let cluster = servers(1).await;
    cluster.travel_to("2026-01-01T00:00:00Z");
    let taylor = cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            Rewards::award(&taylor, 40).await.unwrap();
            taylor
        })
        .await;

    let fake = cluster.on(0, async || mail::fake()).await;
    cluster.travel_to("2026-12-20T00:00:00Z");
    for _ in 0..2 {
        cluster
            .app()
            .command("rewards:expire")
            .await
            .assert_successful();
    }
    fake.assert_queued_times::<PointsExpiringMail>(1);
    fake.assert_queued_where::<PointsExpiringMail>(|queued| {
        queued.has_to(&taylor.email)
            && queued.subject() == "40 of your points expire on January 1, 2027"
            && queued
                .html()
                .is_some_and(|html| html.contains("Spend them"))
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_owner_without_an_address_gets_no_mail() {
    let cluster = servers(1).await;
    cluster
        .on(0, async || {
            let fake = mail::fake();
            let nobody = create!(User {
                name: "Nobody",
                email: "",
            })
            .await
            .unwrap();
            Rewards::award(&nobody, 1_000).await.unwrap();
            assert_eq!(
                nobody.tier().await.unwrap().map(|tier| tier.name),
                Some("silver".into())
            );
            fake.assert_nothing_sent();
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_notify_nothing_is_mailed() {
    let cluster = cluster_of(
        1,
        RewardsServiceProvider::new().tier(Tier::new("silver", 1_000)),
    )
    .await;
    cluster
        .on(0, async || {
            let fake = mail::fake();
            let taylor = user("Taylor").await;
            Rewards::award(&taylor, 1_000).await.unwrap();
            fake.assert_nothing_sent();
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn awards_on_servers_at_once_mail_one_new_tier() {
    let cluster = servers(3).await;
    let taylor = cluster.on(0, async || user("Taylor").await).await;
    let fakes = fakes(&cluster).await;
    cluster
        .race(6, |_| {
            let taylor = taylor.clone();
            Box::pin(async move { Rewards::award(&taylor, 200).await.unwrap() })
        })
        .await;
    let mails: usize = fakes
        .iter()
        .map(|fake| fake.queued::<TierChangedMail>().len())
        .sum();
    assert_eq!(mails, 1);
}
