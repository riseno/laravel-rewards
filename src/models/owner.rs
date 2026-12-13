use std::future::Future;

use laravel::db;
use laravel::model::Model;

use crate::service_provider::Program;
use crate::{LedgerEntry, PointsAccount, Tier};

/// Whose points: the model's table and key, and the organization whose program they're in, `0`
/// outside one. A command that works through accounts builds one from an account's columns.
#[derive(Clone, Debug)]
pub(crate) struct Owner {
    pub(crate) kind: String,
    pub(crate) id: i64,
    pub(crate) organization: i64,
}

impl Owner {
    /// The owner of `model`'s points, in the current organization's program.
    pub(crate) fn of<M: HasPoints>(model: &M) -> Self {
        Self {
            kind: M::META.table.to_owned(),
            id: M::META.key.get(model).to_i64(),
            organization: current_organization(),
        }
    }

    /// The owner's account, as a query: one row or none.
    pub(crate) fn account(&self) -> db::Builder<PointsAccount> {
        PointsAccount::query().filter(
            PointsAccount::owner_type.eq(self.kind.as_str())
                & PointsAccount::owner_id.eq(self.id)
                & PointsAccount::organization_id.eq(self.organization),
        )
    }
}

#[cfg(feature = "organization")]
pub(crate) fn current_organization() -> i64 {
    laravel_organization::Organization::current().map_or(0, |organization| organization.id)
}

#[cfg(not(feature = "organization"))]
pub(crate) fn current_organization() -> i64 {
    0
}

/// The key of a model that has points: the `u64` that `laravel new` generates, or an `i64`. The
/// account keeps it as an `i64`.
///
/// ```
/// use laravel_rewards::OwnerKey;
///
/// assert_eq!(42_u64.to_i64(), 42);
/// ```
pub trait OwnerKey: Copy + Send + Sync + 'static + private::Sealed {
    /// The key as the account keeps it.
    fn to_i64(self) -> i64;
}

impl OwnerKey for i64 {
    fn to_i64(self) -> i64 {
        self
    }
}

// A bijection, so a key past `i64::MAX`, which no database's sequence reaches, still names one
// model...
impl OwnerKey for u64 {
    fn to_i64(self) -> i64 {
        self.cast_signed()
    }
}

mod private {
    pub trait Sealed {}
    impl Sealed for i64 {}
    impl Sealed for u64 {}
}

/// A model that earns and spends points, such as the application's user, as Cashier's
/// `Billable` is. Implement it with an empty `impl`:
///
/// ```no_run
/// use laravel::model::model;
/// use laravel_rewards::prelude::*;
///
/// #[model]
/// pub struct User {
///     pub id: u64,
///     pub name: String,
///     pub email: String,
/// }
///
/// impl HasPoints for User {}
///
/// # async fn example(user: User) -> laravel::Result<()> {
/// Rewards::award(&user, 50).for_("signup").await?;
/// assert_eq!(user.points().await?, 50);
/// # Ok(()) }
/// ```
///
/// Its account is made the first time it earns, one per model and, with the `organization`
/// feature, per organization: the current one's, so each organization runs a program of its own.
pub trait HasPoints: Model<Key: OwnerKey> {
    /// The points it can spend now: its balance less what has expired, `0` before it earns any.
    ///
    /// ```no_run
    /// # async fn example(user: impl laravel_rewards::HasPoints) -> laravel::Result<()> {
    /// let points = user.points().await?;
    /// # Ok(()) }
    /// ```
    fn points(&self) -> impl Future<Output = laravel::Result<i64>> + Send {
        let owner = Owner::of(self);
        async move {
            match owner.account().first().await? {
                Some(account) => crate::rules::expiry::spendable(&account).await,
                None => Ok(0),
            }
        }
    }

    /// Its ledger, newest first: a query, so `.limit(20)`, `.paginate(..)` and filters such as
    /// `LedgerEntry::kind.eq(EntryKind::Earned)` work on it.
    ///
    /// ```no_run
    /// # async fn example(user: impl laravel_rewards::HasPoints) -> laravel::Result<()> {
    /// let recent = user.points_history().limit(20).get().await?;
    /// # Ok(()) }
    /// ```
    fn points_history(&self) -> db::Builder<LedgerEntry> {
        let account = Owner::of(self).account().select_column(PointsAccount::id);
        LedgerEntry::query()
            .filter(LedgerEntry::account_id.is_in(account))
            .latest(LedgerEntry::id)
    }

    /// Its account, with the cached balance and tier, or `None` before it earns.
    ///
    /// ```no_run
    /// # async fn example(user: impl laravel_rewards::HasPoints) -> laravel::Result<()> {
    /// if let Some(account) = user.points_account().await? {
    ///     println!("{} points, tier {:?}", account.balance, account.tier);
    /// }
    /// # Ok(()) }
    /// ```
    fn points_account(
        &self,
    ) -> impl Future<Output = laravel::Result<Option<PointsAccount>>> + Send {
        let owner = Owner::of(self);
        async move { owner.account().first().await }
    }

    /// Its tier, or `None` below the lowest. A tier it no longer qualifies for stays until its
    /// grace ends, `REWARDS_TIER_GRACE_DAYS` after its points fell short, however late
    /// `rewards:tiers` runs.
    ///
    /// ```no_run
    /// # async fn example(user: impl laravel_rewards::HasPoints) -> laravel::Result<()> {
    /// let tier = user.tier().await?.map_or("Member".to_owned(), |tier| tier.name);
    /// # Ok(()) }
    /// ```
    fn tier(&self) -> impl Future<Output = laravel::Result<Option<Tier>>> + Send {
        let owner = Owner::of(self);
        async move {
            let Some(account) = owner.account().first().await? else {
                return Ok(None);
            };
            let program = laravel::resolve::<Program>().await?;
            Ok(crate::tiers::tier(&account, &program).await?.cloned())
        }
    }

    /// Whether its tier has the perk `perk`, such as `free_shipping`. A tier has only its own
    /// perks, not those of the tiers below it.
    ///
    /// ```no_run
    /// # async fn example(user: impl laravel_rewards::HasPoints) -> laravel::Result<()> {
    /// let shipping = if user.has_perk("free_shipping").await? { 0 } else { 499 };
    /// # Ok(()) }
    /// ```
    fn has_perk(&self, perk: &str) -> impl Future<Output = laravel::Result<bool>> + Send {
        let tier = self.tier();
        let perk = perk.to_owned();
        async move { Ok(tier.await?.is_some_and(|tier| tier.perks.contains(&perk))) }
    }
}
