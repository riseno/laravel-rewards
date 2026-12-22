//! A family's kids, people without an account keyed by a UUID, earn and redeem points inside
//! laravel-organization's row-level security, as an application's role that isn't a superuser
//! and has no BYPASSRLS: another family's points, rewards and redemptions are out of reach, to
//! the package and to the database, and the commands, the export and the purge work as that
//! role. On MySQL and SQLite the guard keeps the families apart alone.

#![cfg(feature = "organization")]

mod common;

use common::{Cluster, User, application, cluster_with, user};
use laravel::auth::Authenticatable;
use laravel::db;
use laravel::foundation::ApplicationBuilder;
use laravel::hash::PasswordHash;
use laravel::model::{ModelNotFound, create, model};
use laravel::storage;
use laravel::str::Uuid;
use laravel::testing::prelude::*;
use laravel::time::{Timestamp, ToSpan};
use laravel_organization::prelude::*;
use laravel_organization::{HasOrganizations, OrganizationServiceProvider, rls};
use laravel_rewards::prelude::*;
use laravel_rewards::{Fulfilment, Fulfils};

laravel::db::migrations!(fn rls_migrations = "tests/rls-migrations");

/// Someone in a family: a kid has no account.
#[belongs_to_organization]
#[model(table = "people")]
pub struct Person {
    pub id: Uuid,
    pub organization_id: i64,
    pub name: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl HasPoints for Person {}

impl Authenticatable for User {
    type Id = u64;

    fn auth_id(&self) -> u64 {
        self.id
    }

    fn auth_password(&self) -> Option<&PasswordHash> {
        None
    }

    fn remember_token(&self) -> Option<&str> {
        None
    }
}

impl HasOrganizations for User {}

/// A parent hands the reward over later, or turns it down.
struct Parent;

impl Fulfils for Parent {
    async fn fulfil(&self, _: &Redemption, _: &Reward) -> laravel::Result<Fulfilment> {
        Ok(Fulfilment::Later)
    }
}

const TABLES: [&str; 4] = [
    "rewards_accounts",
    "rewards_entries",
    "rewards_rewards",
    "rewards_redemptions",
];

fn postgres() -> bool {
    std::env::var("TEST_DATABASE_URL").is_ok_and(|url| url.starts_with("postgres"))
}

fn families_app(url: &str) -> ApplicationBuilder {
    application(url)
        .with_migrations(rls_migrations())
        .with_env("REWARDS_EXPIRE_AFTER_DAYS", "30")
        .with_providers(|providers| {
            providers.add(RewardsServiceProvider::new().fulfil("parent", Parent));
            providers.add(OrganizationServiceProvider::<User>::new().row_level_security());
        })
}

/// The database, migrated by its owner, and the application connected as `rewards_app` on
/// PostgreSQL, which refuses to start unless row-level security protects every scoped table.
async fn families() -> (Cluster, Application) {
    let cluster = cluster_with(1, |url, _| families_app(url)).await;
    let (url, required) = if postgres() {
        let url = cluster
            .url
            .replacen("://postgres:password@", "://rewards_app:password@", 1);
        (url, "true")
    } else {
        (cluster.url.clone(), "false")
    };
    let app = families_app(&url)
        .with_env("ORGANIZATION_REQUIRE_RLS", required)
        .create();
    app.travel_to("2026-12-22T09:00:00Z".parse::<Timestamp>().unwrap());
    (cluster, app)
}

async fn family(name: &str, owner: &User) -> Organization {
    create!(Organization {
        name,
        owner_id: owner.id.cast_signed()
    })
    .await
    .unwrap()
}

/// The rows of each rewards table that the database shows `family`, with the guard off, so
/// row-level security alone decides.
async fn rows(family: &Organization) -> Vec<u64> {
    family
        .execute(|| without_organization_scope(counts()))
        .await
        .unwrap()
}

async fn counts() -> laravel::Result<Vec<u64>> {
    let mut counts = Vec::new();
    for table in TABLES {
        counts.push(db::table(table).count().await?);
    }
    Ok(counts)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_kid_earns_and_redeems_held_rewards_in_their_family_alone() {
    let (_cluster, app) = families().await;
    let (smiths, joneses, leo, ice_cream, film) = app
        .scope(async || {
            let smiths = family("Smiths", &user("Sam").await).await;
            let joneses = family("Joneses", &user("Alex").await).await;
            let (leo, ice_cream, film) = smiths
                .execute(|| async {
                    let leo = create!(Person { name: "Leo" }).await?;
                    Rewards::award(&leo, 50).for_("dishes").await?;
                    let ice_cream = Reward::make("Ice cream", 30).fulfilled_by("parent");
                    let ice_cream = Rewards::redeem(&leo, &ice_cream.await?).await?;
                    let film = Reward::make("Film night", 20).fulfilled_by("parent");
                    let film = Rewards::redeem(&leo, &film.await?).await?;
                    Ok((leo, ice_cream, film))
                })
                .await
                .unwrap();
            (smiths, joneses, leo, ice_cream, film)
        })
        .await;
    assert_eq!(
        (ice_cream.status, film.status),
        (RedemptionStatus::Held, RedemptionStatus::Held)
    );

    app.scope(async || {
        // Held, the points are spent until a parent says...
        assert_eq!(smiths.execute(|| leo.points()).await.unwrap(), 0);
        joneses
            .execute(|| async {
                assert_eq!(leo.points().await?, 0);
                assert!(leo.points_account().await?.is_none());
                assert!(Reward::catalog().get().await?.is_empty());
                assert_eq!(Redemption::scoped().count().await?, 0);
                for theirs in [
                    Rewards::fulfil(&ice_cream).await,
                    Rewards::release(&film).await,
                ] {
                    let missing = theirs.unwrap_err();
                    assert_eq!(
                        missing
                            .downcast_ref::<ModelNotFound>()
                            .map(|found| found.model),
                        Some("Redemption")
                    );
                }
                Ok(())
            })
            .await
            .unwrap();
        // ...and on PostgreSQL the database itself shows another family none of the rows.
        if postgres() {
            assert_eq!(rows(&smiths).await, [1, 3, 2, 2]);
            assert_eq!(rows(&joneses).await, [0, 0, 0, 0]);
        }

        // A parent hands the ice cream over, and turns film night down: its points come back.
        let (fulfilled, released) = smiths
            .execute(|| async {
                Ok((
                    Rewards::fulfil(&ice_cream).await?,
                    Rewards::release(&film).await?,
                ))
            })
            .await
            .unwrap();
        assert_eq!(fulfilled.status, RedemptionStatus::Fulfilled);
        assert_eq!(released.status, RedemptionStatus::Released);
        let again = smiths
            .execute(|| Rewards::release(&film))
            .await
            .unwrap_err();
        assert!(again.is_already_released(), "{again}");
        let (points, kinds) = smiths
            .execute(|| async {
                Ok((
                    leo.points().await?,
                    leo.points_history().pluck(LedgerEntry::kind).await?,
                ))
            })
            .await
            .unwrap();
        assert_eq!(points, 20);
        let owner = smiths
            .execute(|| async {
                let account = leo.points_account().await?.expect("Leo's account");
                account.owner::<Person>().await
            })
            .await
            .unwrap();
        assert_eq!(owner.map(|person| person.id), Some(leo.id));
        assert_eq!(
            kinds,
            [
                EntryKind::Released,
                EntryKind::Redeemed,
                EntryKind::Redeemed,
                EntryKind::Earned
            ]
        );

        // Outside any family, row-level security refuses the read rather than show nothing.
        if postgres() {
            let refused = leo.points().await.unwrap_err().to_string();
            assert!(
                refused.contains("No organization is set for row-level security"),
                "{refused}"
            );
        }
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_commands_export_and_purge_work_through_row_level_security() {
    let (_cluster, app) = families().await;
    let (smiths, joneses, leo) = app
        .scope(async || {
            let smiths = family("Smiths", &user("Sam").await).await;
            let joneses = family("Joneses", &user("Alex").await).await;
            let leo = smiths
                .execute(|| async {
                    let leo = create!(Person { name: "Leo" }).await?;
                    Rewards::award(&leo, 50).for_("dishes").await?;
                    let film = Reward::make("Film night", 20).fulfilled_by("parent");
                    Rewards::redeem(&leo, &film.await?).await?;
                    Ok(leo)
                })
                .await
                .unwrap();
            joneses
                .execute(|| async {
                    let maya = create!(Person { name: "Maya" }).await?;
                    Rewards::award(&maya, 10).for_("homework").await?;
                    Ok(())
                })
                .await
                .unwrap();
            (smiths, joneses, leo)
        })
        .await;

    // The hourly and daily commands read every family's accounts, and write in each one's...
    app.travel(31.days());
    app.command("rewards:expire")
        .await
        .assert_successful()
        .assert_error_output_contains("Wrote off expired points on 2 accounts");
    app.command("rewards:tiers").await.assert_successful();

    app.scope(async || {
        let kinds = smiths
            .execute(|| leo.points_history().pluck(LedgerEntry::kind))
            .await
            .unwrap();
        assert_eq!(
            kinds,
            [EntryKind::Expired, EntryKind::Redeemed, EntryKind::Earned]
        );

        // The family's export has its points, and its purge takes them, the Joneses' left.
        let export = smiths.export().await.unwrap();
        let exported: Vec<usize> = TABLES
            .iter()
            .map(|table| export[*table].as_array().map_or(0, Vec::len))
            .collect();
        assert_eq!(exported, [1, 3, 1, 1]);
        storage::fake("local").unwrap();
        smiths.purge().await.unwrap();
        assert_eq!(rls::bypass(counts).await.unwrap(), [1, 2, 0, 0]);
        if postgres() {
            assert_eq!(rows(&joneses).await, [1, 2, 0, 0]);
        }
    })
    .await;
}
