use std::future::{Future, IntoFuture};

use laravel::db;
use laravel::model::Model;

use crate::service_provider::Program;
use crate::{LedgerEntry, PointsAccount, Tier};

/// Whose points: the model's table and key, and the organization whose program they're in, `0`
/// outside one. The key is kept as text, so any model key fits: a `u64`, an `i64`, a `Uuid`, a
/// `Ulid` or a `String`.
#[derive(Clone, Debug)]
pub(crate) struct Owner {
    pub(crate) kind: String,
    pub(crate) id: String,
    pub(crate) organization: i64,
}

impl Owner {
    /// The owner of `model`'s points, in the current organization's program.
    pub(crate) fn of<M: HasPoints>(model: &M) -> Self {
        Self {
            kind: M::META.table.to_owned(),
            id: M::META.key.get(model).to_string(),
            organization: current_organization(),
        }
    }

    /// The owner of `account`'s points, as a command that works through accounts finds them.
    pub(crate) fn of_account(account: &PointsAccount) -> Self {
        Self {
            kind: account.owner_type.clone(),
            id: account.owner_id.clone(),
            organization: account.organization_id,
        }
    }

    /// The owner's account, as a query: one row or none.
    pub(crate) fn account(&self) -> db::Builder<PointsAccount> {
        PointsAccount::query().filter(
            PointsAccount::owner_type.eq(self.kind.as_str())
                & PointsAccount::owner_id.eq(self.id.as_str())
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

/// Run `work` across organizations: past row-level security and laravel-organization's guard,
/// as `rls::bypass` does, for a command's read of every organization's accounts and a write to
/// an organization that isn't the current one.
#[cfg(feature = "organization")]
pub(crate) async fn across<T, F>(work: impl FnOnce() -> F) -> laravel::Result<T>
where
    F: IntoFuture<Output = laravel::Result<T>>,
{
    laravel_organization::rls::bypass(work).await
}

#[cfg(not(feature = "organization"))]
pub(crate) async fn across<T, F>(work: impl FnOnce() -> F) -> laravel::Result<T>
where
    F: IntoFuture<Output = laravel::Result<T>>,
{
    work().await
}

/// Run `work` in organization `id`, as `execute` does, so its rows are in reach and its listeners
/// hear it there; across organizations for `0`. `None` when the organization is gone.
#[cfg(feature = "organization")]
pub(crate) async fn within<T, F>(id: i64, work: impl FnOnce() -> F) -> laravel::Result<Option<T>>
where
    F: IntoFuture<Output = laravel::Result<T>>,
{
    if id == 0 {
        return across(work).await.map(Some);
    }
    let organization = laravel_organization::Organization::query().find(id).await?;
    match organization {
        Some(organization) => organization.execute(work).await.map(Some),
        None => Ok(None),
    }
}

#[cfg(not(feature = "organization"))]
pub(crate) async fn within<T, F>(_: i64, work: impl FnOnce() -> F) -> laravel::Result<Option<T>>
where
    F: IntoFuture<Output = laravel::Result<T>>,
{
    work().await.map(Some)
}

/// A model that earns and spends points, such as the application's user, as Cashier's
/// `Billable` is, or any other model, whatever its key: a `u64`, an `i64`, a `Uuid`, a `Ulid` or
/// a `String`. Implement it with an empty `impl`:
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
pub trait HasPoints: Model {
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
        let owner = Owner::of(self);
        LedgerEntry::query()
            .filter(
                LedgerEntry::account_id.is_in(owner.account().select_column(PointsAccount::id))
                    & LedgerEntry::organization_id.eq(owner.organization),
            )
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
