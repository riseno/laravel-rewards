use std::future::{Future, IntoFuture};
use std::pin::Pin;

use laravel::db;
use laravel::time::Timestamp;
use laravel_currency::Money;
use serde_json::{Value, json};

use crate::models::ATTEMPTS;
use crate::models::owner::Owner;
use crate::{
    EntryKind, Error, HasPoints, LedgerEntry, PointsAccount, PointsEarned, PointsSpent,
    RewardsConfig,
};

/// Points in and out of the ledger: `Rewards::award(&user, 50).for_("signup").await?`. Each call
/// locks the owner's account, writes one entry, and moves the cached balance with it, in one
/// transaction, so servers at once never lose a point or spend one twice.
///
/// ```no_run
/// use laravel_rewards::prelude::*;
///
/// # async fn example(user: impl HasPoints) -> laravel::Result<()> {
/// Rewards::award(&user, 50).for_("signup").await?;
/// Rewards::deduct(&user, 20).for_("donation").await?;
/// assert_eq!(user.points().await?, 30);
/// # Ok(()) }
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Rewards;

impl Rewards {
    /// Give `owner` `points`, as an [`Earned`](EntryKind::Earned) entry that expires after
    /// `REWARDS_EXPIRE_AFTER_DAYS`, and dispatch [`PointsEarned`].
    ///
    /// ```no_run
    /// use laravel_rewards::prelude::*;
    ///
    /// # async fn example(user: impl HasPoints) -> laravel::Result<()> {
    /// Rewards::award(&user, 100).for_("birthday").key("birthday:2026").await?;
    /// # Ok(()) }
    /// ```
    pub fn award<M: HasPoints>(owner: &M, points: i64) -> PendingPoints {
        PendingPoints::new(Owner::of(owner), EntryKind::Earned, points)
    }

    /// Take `points` from `owner`, as a [`Spent`](EntryKind::Spent) entry, and dispatch
    /// [`PointsSpent`]. It fails with [`Error::NotEnoughPoints`], and changes nothing, when
    /// they can spend fewer.
    ///
    /// ```no_run
    /// use laravel_rewards::prelude::*;
    ///
    /// # async fn example(user: impl HasPoints) -> laravel::Result<()> {
    /// Rewards::deduct(&user, 500).for_("raffle ticket").await?;
    /// # Ok(()) }
    /// ```
    pub fn deduct<M: HasPoints>(owner: &M, points: i64) -> PendingPoints {
        PendingPoints::new(Owner::of(owner), EntryKind::Spent, points)
    }
}

/// An award or a deduction to make: give it a reason, metadata and a key, then `.await` it for
/// the [`LedgerEntry`] it writes.
///
/// ```no_run
/// use laravel_rewards::prelude::*;
///
/// # async fn example(user: impl HasPoints) -> laravel::Result<()> {
/// let entry = Rewards::award(&user, 25)
///     .for_("review")
///     .metadata(serde_json::json!({ "product": 42 }))
///     .key("review:42")
///     .await?;
/// # Ok(()) }
/// ```
#[derive(Clone, Debug)]
#[must_use = "an award or deduction does nothing until it's awaited"]
pub struct PendingPoints {
    owner: Owner,
    kind: EntryKind,
    points: i64,
    reason: Option<String>,
    metadata: Value,
    key: Option<String>,
}

impl PendingPoints {
    fn new(owner: Owner, kind: EntryKind, points: i64) -> Self {
        Self {
            owner,
            kind,
            points,
            reason: None,
            metadata: json!({}),
            key: None,
        }
    }

    /// Why, as the history shows it, such as `signup`.
    ///
    /// ```no_run
    /// # async fn example(user: impl laravel_rewards::HasPoints) -> laravel::Result<()> {
    /// laravel_rewards::Rewards::award(&user, 50).for_("signup").await?;
    /// # Ok(()) }
    /// ```
    pub fn for_(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    /// The application's own details, kept on the entry: a JSON object.
    ///
    /// ```no_run
    /// # async fn example(user: impl laravel_rewards::HasPoints) -> laravel::Result<()> {
    /// laravel_rewards::Rewards::award(&user, 10).metadata(serde_json::json!({ "survey": 7 })).await?;
    /// # Ok(()) }
    /// ```
    pub fn metadata(mut self, metadata: Value) -> Self {
        self.metadata = metadata;
        self
    }

    /// Make it once only: a second call with `key` for the owner, from a retried job or another
    /// server, writes nothing and returns the first call's entry.
    ///
    /// ```no_run
    /// # async fn example(user: impl laravel_rewards::HasPoints) -> laravel::Result<()> {
    /// laravel_rewards::Rewards::award(&user, 50).key("signup").await?;
    /// laravel_rewards::Rewards::award(&user, 50).key("signup").await?; // the same entry
    /// # Ok(()) }
    /// ```
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    async fn post(self) -> laravel::Result<LedgerEntry> {
        if self.points <= 0 {
            return Err(Error::invalid(format!(
                "{} points can't be awarded or deducted: give a positive number, as deduct takes points away",
                self.points
            ))
            .into());
        }
        locked(&self.owner, async |account| {
            if let Some(entry) = keyed(account, self.key.as_deref(), self.kind).await? {
                return Ok(entry);
            }
            let earns = self.kind == EntryKind::Earned;
            let mut posting =
                Posting::new(self.kind, if earns { self.points } else { -self.points });
            posting.reason = self.reason;
            posting.metadata = self.metadata;
            posting.key = self.key;
            if earns {
                return earned(account, posting).await;
            }
            let entry = spend(account, posting).await?;
            PointsSpent {
                account: account.clone(),
                entry: entry.clone(),
            }
            .dispatch()
            .await?;
            Ok(entry)
        })
        .await
    }
}

impl IntoFuture for PendingPoints {
    type Output = laravel::Result<LedgerEntry>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.post())
    }
}

/// One entry to write: what [`post`] takes.
#[derive(Clone, Debug)]
pub(crate) struct Posting {
    pub(crate) kind: EntryKind,
    /// Signed: positive in, negative out.
    pub(crate) points: i64,
    pub(crate) reason: Option<String>,
    pub(crate) metadata: Value,
    pub(crate) key: Option<String>,
    pub(crate) expires_at: Option<Timestamp>,
    pub(crate) reverses: Option<i64>,
    pub(crate) spend: Option<Money>,
}

impl Posting {
    pub(crate) fn new(kind: EntryKind, points: i64) -> Self {
        Self {
            kind,
            points,
            reason: None,
            metadata: json!({}),
            key: None,
            expires_at: None,
            reverses: None,
            spend: None,
        }
    }
}

/// Run `work` on the owner's account, locked, in a transaction tried again should the database
/// make it a deadlock's victim: so `work` may run more than once, and must only write through
/// the database. Inside a transaction of the application's, it's a savepoint of it.
pub(crate) async fn locked<T>(
    owner: &Owner,
    work: impl AsyncFnOnce(&mut PointsAccount) -> laravel::Result<T> + Clone,
) -> laravel::Result<T> {
    PointsAccount::prepare(owner).await?;
    db::transaction_with_attempts(ATTEMPTS, async |_| {
        let mut account = PointsAccount::lock(owner).await?;
        work(&mut account).await
    })
    .await
}

/// The entry already written on the locked `account` with `key`, if any, and an error if it's
/// another `kind` of change's: a deduction's key that returned an award would pass for spent.
pub(crate) async fn keyed(
    account: &PointsAccount,
    key: Option<&str>,
    kind: EntryKind,
) -> laravel::Result<Option<LedgerEntry>> {
    let Some(key) = key else {
        return Ok(None);
    };
    let entry = LedgerEntry::query()
        .filter(LedgerEntry::account_id.eq(account.id) & LedgerEntry::idempotency_key.eq(key))
        .first()
        .await?;
    if let Some(entry) = &entry
        && entry.kind != kind
    {
        return Err(Error::invalid(format!(
            "the key {key:?} was used for a change of kind {:?}, not {kind:?}: give each change a key of its own",
            entry.kind
        ))
        .into());
    }
    Ok(entry)
}

/// Write `posting` on the locked `account`, with the balance after it, and move the account's
/// cached balance to it, in the caller's transaction.
pub(crate) async fn post(
    account: &mut PointsAccount,
    posting: Posting,
) -> laravel::Result<LedgerEntry> {
    let balance = account.balance.checked_add(posting.points).ok_or_else(|| {
        Error::invalid(format!(
            "{} points would take the balance of {} past what it can hold: give fewer",
            posting.points, account.balance
        ))
    })?;
    let entry = LedgerEntry::create()
        .account_id(account.id)
        .kind(posting.kind)
        .points(posting.points)
        .balance(balance)
        .reason(posting.reason)
        .metadata(posting.metadata)
        .idempotency_key(posting.key)
        .expires_at(posting.expires_at)
        .reverses(posting.reverses)
        .spend_amount(posting.spend.map(|spend| spend.amount))
        .spend_currency(posting.spend.map(|spend| spend.currency.code().to_owned()))
        .await?;
    PointsAccount::query()
        .filter(PointsAccount::id.eq(account.id))
        .update()
        .balance(balance)
        .await?;
    account.balance = balance;
    Ok(entry)
}

/// Write `posting`, points earned, on the locked `account`: they expire after
/// `REWARDS_EXPIRE_AFTER_DAYS`, may move the account up a tier, and dispatch [`PointsEarned`].
pub(crate) async fn earned(
    account: &mut PointsAccount,
    mut posting: Posting,
) -> laravel::Result<LedgerEntry> {
    posting.expires_at = RewardsConfig::current().expires_at(laravel::now().timestamp());
    let entry = post(account, posting).await?;
    crate::tiers::evaluate(account, 0).await?;
    PointsEarned {
        account: account.clone(),
        entry: entry.clone(),
    }
    .dispatch()
    .await?;
    Ok(entry)
}

/// Write `posting`, points out as negative points, on the locked `account` once what has expired
/// is written off: it fails with [`Error::NotEnoughPoints`], and writes nothing, when the account
/// can spend fewer. The caller dispatches its own event.
pub(crate) async fn spend(
    account: &mut PointsAccount,
    posting: Posting,
) -> laravel::Result<LedgerEntry> {
    crate::rules::expiry::sweep(account).await?;
    let needed = -posting.points;
    if account.balance < needed {
        return Err(Error::NotEnoughPoints {
            balance: account.balance.max(0),
            needed,
        }
        .into());
    }
    post(account, posting).await
}
