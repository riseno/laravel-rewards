//! `Rewards::reverse(&user, key)`: a refund takes back what the earned entry with `key` gave.

use std::future::{Future, IntoFuture};
use std::pin::Pin;

use laravel_currency::{Money, Rounding};
use serde_json::{Value, json};

use crate::models::ledger::{Posting, keyed, locked, post};
use crate::models::owner::Owner;
use crate::rules::earn::round_points;
use crate::rules::expiry::sweep;
use crate::{
    EntryKind, Error, HasPoints, LedgerEntry, PointsReversed, Reversal, Rewards, RewardsConfig,
};

impl Rewards {
    /// Take back the points `owner` earned with the key `key`: all of them, or with
    /// [`refund`](PendingReversal::refund) the share the refund is of what was spent. It writes a
    /// [`Reversed`](EntryKind::Reversed) entry and dispatches [`PointsReversed`], once for its
    /// own key, `reverse:{key}` unless it's given one. It fails with [`Error::NotEarned`] when
    /// nothing was earned with `key`; points that have expired, or that refunds took back
    /// already, write nothing.
    ///
    /// ```no_run
    /// use laravel_rewards::prelude::*;
    ///
    /// # async fn example(user: impl HasPoints) -> laravel::Result<()> {
    /// Rewards::reverse(&user, "order:7").await?;
    /// # Ok(()) }
    /// ```
    pub fn reverse<M: HasPoints>(owner: &M, key: impl Into<String>) -> PendingReversal {
        PendingReversal {
            owner: Owner::of(owner),
            earned: key.into(),
            refund: None,
            reason: None,
            key: None,
        }
    }
}

/// Points to take back: give it the refund, a reason and a key, then `.await` it for the
/// [`LedgerEntry`] it writes, or `None` when there's nothing left to take back.
///
/// ```no_run
/// use laravel_rewards::prelude::*;
///
/// # async fn example(user: impl HasPoints) -> laravel::Result<()> {
/// let entry = Rewards::reverse(&user, "order:7")
///     .refund(Money::of("10.00", "USD")?)
///     .for_("refund")
///     .key("refund:3")
///     .await?;
/// # Ok(()) }
/// ```
#[derive(Clone, Debug)]
#[must_use = "a reversal does nothing until it's awaited"]
pub struct PendingReversal {
    owner: Owner,
    earned: String,
    refund: Option<Money>,
    reason: Option<String>,
    key: Option<String>,
}

impl PendingReversal {
    /// Take back only the share `refund` is of the earned entry's spend. Shares add up: each
    /// refund takes back the rounded share of all the refunds so far, less what was taken back
    /// already, so refunds that add up to the spend take back every point. Give each its own
    /// [`key`](Self::key).
    ///
    /// ```no_run
    /// # use laravel_rewards::prelude::*;
    /// # async fn example(user: impl HasPoints) -> laravel::Result<()> {
    /// Rewards::reverse(&user, "order:7").refund(Money::of("10.00", "USD")?).key("refund:3").await?;
    /// # Ok(()) }
    /// ```
    pub fn refund(mut self, refund: Money) -> Self {
        self.refund = Some(refund);
        self
    }

    /// Why, as the history shows it, such as `refund`.
    ///
    /// ```no_run
    /// # async fn example(user: impl laravel_rewards::HasPoints) -> laravel::Result<()> {
    /// laravel_rewards::Rewards::reverse(&user, "order:7").for_("chargeback").await?;
    /// # Ok(()) }
    /// ```
    pub fn for_(mut self, reason: impl Into<String>) -> Self {
        self.reason = Some(reason.into());
        self
    }

    /// The reversal's own key, in place of `reverse:{key}`: a second call with it writes nothing
    /// and returns the first call's entry.
    ///
    /// ```no_run
    /// # use laravel_rewards::prelude::*;
    /// # async fn example(user: impl HasPoints) -> laravel::Result<()> {
    /// Rewards::reverse(&user, "order:7").refund(Money::of("5.00", "USD")?).key("refund:4").await?;
    /// # Ok(()) }
    /// ```
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// In organization `id`'s program, whichever is current.
    #[cfg(any(feature = "invoices", feature = "ticketing"))]
    pub(crate) fn organization(mut self, id: i64) -> Self {
        self.owner.organization = id;
        self
    }

    async fn post(self) -> laravel::Result<Option<LedgerEntry>> {
        let key = self
            .key
            .unwrap_or_else(|| format!("reverse:{}", self.earned));
        // An owner who never earned has no account, and a reversal doesn't make one for them...
        if !self.owner.account().exists().await? {
            return Err(Error::NotEarned { key: self.earned }.into());
        }
        locked(&self.owner, async |account| {
            let earned = LedgerEntry::query()
                .filter(
                    LedgerEntry::account_id.eq(account.id)
                        & LedgerEntry::kind.eq(EntryKind::Earned)
                        & LedgerEntry::idempotency_key.eq(self.earned.as_str()),
                )
                .first()
                .await?
                .ok_or_else(|| Error::NotEarned {
                    key: self.earned.clone(),
                })?;
            if let Some(entry) = keyed(account, Some(&key), EntryKind::Reversed).await? {
                if entry.reverses != Some(earned.id) {
                    return Err(Error::invalid(format!(
                        "the key {key:?} took back points {:?} didn't earn: give each reversal a key of its own",
                        self.earned
                    ))
                    .into());
                }
                return Ok(Some(entry));
            }
            sweep(account).await?;
            if earned
                .expires_at
                .is_some_and(|at| at <= laravel::now().timestamp())
            {
                return Ok(None);
            }
            let before = LedgerEntry::query()
                .filter(
                    LedgerEntry::account_id.eq(account.id)
                        & LedgerEntry::kind.eq(EntryKind::Reversed)
                        & LedgerEntry::reverses.eq(earned.id),
                )
                .get()
                .await?;
            let taken: i64 = before
                .iter()
                .map(|entry| -entry.points + forgiven(entry))
                .sum();
            let config = RewardsConfig::current();
            let share = match self.refund {
                None => earned.points,
                Some(refund) => {
                    let refunded: i64 = before.iter().filter_map(|entry| entry.spend_amount).sum();
                    share(&earned, refund, refunded, config.rounding)?
                }
            };
            if taken >= earned.points {
                return Ok(None);
            }
            // A refund too small for a point still writes its entry, so its spend counts in the
            // share of the refunds after it...
            let take = (share - taken).max(0);
            let points = if config.reversal == Reversal::UpToBalance {
                take.min(account.balance.max(0))
            } else {
                take
            };
            let mut posting = Posting::new(EntryKind::Reversed, -points);
            posting.reason = self.reason;
            posting.key = Some(key);
            posting.reverses = Some(earned.id);
            posting.expires_at = earned.expires_at;
            posting.spend = self.refund;
            if points < take {
                posting.metadata = json!({ "forgiven": take - points });
            }
            let entry = post(account, posting).await?;
            crate::tiers::evaluate(account, take).await?;
            PointsReversed {
                account: account.clone(),
                entry: entry.clone(),
            }
            .dispatch()
            .await?;
            Ok(Some(entry))
        })
        .await
    }
}

impl IntoFuture for PendingReversal {
    type Output = laravel::Result<Option<LedgerEntry>>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.post())
    }
}

/// The points of `earned` that `refund`, after the refunds of `refunded` before it, takes back
/// in all: the rounded share of its spend that they are.
fn share(
    earned: &LedgerEntry,
    refund: Money,
    refunded: i64,
    rounding: Rounding,
) -> Result<i64, Error> {
    let key = earned.idempotency_key.as_deref().unwrap_or_default();
    let (Some(spend), Some(currency)) = (
        earned.spend_amount.filter(|spend| *spend > 0),
        earned.spend_currency.as_deref(),
    ) else {
        return Err(Error::invalid(format!(
            "the points earned with `{key}` weren't for a spend, so a refund has no share of them: take them all back without .refund(..)"
        )));
    };
    if refund.currency.code() != currency {
        return Err(Error::WrongCurrency {
            rule: earned.reason.clone().unwrap_or_default(),
            expected: currency.to_owned(),
            given: refund.currency.code().to_owned(),
        });
    }
    if !refund.is_positive() {
        return Err(Error::invalid(format!(
            "a refund of {refund} takes nothing back: give the amount refunded"
        )));
    }
    let share = round_points(
        i128::from(earned.points) * (i128::from(refunded) + i128::from(refund.amount)),
        i128::from(spend),
        rounding,
    )?;
    Ok(share.min(earned.points))
}

/// The points `entry`, a reversal, forgave rather than took back.
pub(crate) fn forgiven(entry: &LedgerEntry) -> i64 {
    entry
        .metadata
        .get("forgiven")
        .and_then(Value::as_i64)
        .unwrap_or(0)
}
