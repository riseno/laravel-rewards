//! `Rewards::earn(&user, "review")`: a rule's points, times the tier's multiplier and the earn's
//! own, up to its cap.

use std::future::{Future, IntoFuture};
use std::pin::Pin;

use laravel::time::{Dates, Timestamp, ToSpan};
use laravel_currency::{Money, Rounding};
use serde_json::{Value, json};

use crate::models::ledger::{Posting, earned, keyed, locked};
use crate::models::owner::Owner;
use crate::rules::Earns;
use crate::service_provider::Program;
use crate::{EntryKind, Error, HasPoints, LedgerEntry, Period, Rewards, RewardsConfig, Rule};

impl Rewards {
    /// Give `owner` the points of the rule named `rule`: its points, or its points for each
    /// whole amount of the [`spend`](PendingEarn::spend), times their tier's multiplier and the
    /// earn's own [`multiplier`](PendingEarn::multiplier), rounded once with `REWARDS_ROUNDING`,
    /// and no more than its cap leaves. The entry's reason is the rule's name. It fails with
    /// [`Error::UnknownRule`] for a rule the provider doesn't have, and with
    /// [`Error::CapReached`] when the cap leaves none; a spend that earns 0 points writes nothing.
    ///
    /// ```no_run
    /// use laravel_rewards::prelude::*;
    ///
    /// # async fn example(user: impl HasPoints) -> laravel::Result<()> {
    /// Rewards::earn(&user, "review").await?;
    /// Rewards::earn(&user, "purchase")
    ///     .spend(Money::of("42.50", "USD")?)
    ///     .key("order:7")
    ///     .await?;
    /// # Ok(()) }
    /// ```
    pub fn earn<M: HasPoints>(owner: &M, rule: impl Into<String>) -> PendingEarn {
        PendingEarn {
            owner: Owner::of(owner),
            rule: rule.into(),
            spend: None,
            permille: 1_000,
            metadata: json!({}),
            key: None,
        }
    }
}

/// Points to earn by a rule: give it the spend, metadata and a key, then `.await` it for the
/// [`LedgerEntry`] it writes, or `None` when it earns 0 points.
///
/// ```no_run
/// use laravel_rewards::prelude::*;
///
/// # async fn example(user: impl HasPoints) -> laravel::Result<()> {
/// let entry = Rewards::earn(&user, "purchase")
///     .spend(Money::of("19.99", "USD")?)
///     .metadata(serde_json::json!({ "order": 7 }))
///     .key("order:7")
///     .await?;
/// # Ok(()) }
/// ```
#[derive(Clone, Debug)]
#[must_use = "an earn does nothing until it's awaited"]
pub struct PendingEarn {
    owner: Owner,
    rule: String,
    spend: Option<Money>,
    /// The earn's own multiplier in thousandths.
    permille: i64,
    metadata: Value,
    key: Option<String>,
}

impl PendingEarn {
    /// What was spent, which a `per` rule gives points for each whole amount of. The entry
    /// keeps it, so a refund can take back its share.
    ///
    /// ```no_run
    /// # use laravel_rewards::prelude::*;
    /// # async fn example(user: impl HasPoints) -> laravel::Result<()> {
    /// Rewards::earn(&user, "purchase").spend(Money::of("42.50", "USD")?).await?;
    /// # Ok(()) }
    /// ```
    pub fn spend(mut self, spend: Money) -> Self {
        self.spend = Some(spend);
        self
    }

    /// Multiply the points by `multiplier`, to a thousandth, for a bonus such as double points on
    /// Mondays. It stacks with the tier's: `2.0` gives 20 for a rule's 10, and 30 in a tier of
    /// `1.5`, rounded once. The points count against the rule's cap, which gives what it leaves
    /// and then refuses, as it does any earn. A retry with the [`key`](Self::key) returns the
    /// first entry, whatever its multiplier, and a refund takes back the points the entry gave.
    ///
    /// ```no_run
    /// # use laravel_rewards::prelude::*;
    /// # async fn example(user: impl HasPoints, monday: bool) -> laravel::Result<()> {
    /// Rewards::earn(&user, "purchase")
    ///     .spend(Money::of("42.50", "USD")?)
    ///     .multiplier(if monday { 2.0 } else { 1.0 })
    ///     .key("order:7")
    ///     .await?;
    /// # Ok(()) }
    /// ```
    pub fn multiplier(mut self, multiplier: f64) -> Self {
        self.permille = crate::tiers::permille(multiplier);
        self
    }

    /// The application's own details, kept on the entry: a JSON object.
    ///
    /// ```no_run
    /// # async fn example(user: impl laravel_rewards::HasPoints) -> laravel::Result<()> {
    /// laravel_rewards::Rewards::earn(&user, "review").metadata(serde_json::json!({ "product": 42 })).await?;
    /// # Ok(()) }
    /// ```
    pub fn metadata(mut self, metadata: Value) -> Self {
        self.metadata = metadata;
        self
    }

    /// Earn once only: a second call with `key` for the owner, from a retried webhook or another
    /// server, writes nothing and returns the first call's entry.
    ///
    /// ```no_run
    /// # async fn example(user: impl laravel_rewards::HasPoints) -> laravel::Result<()> {
    /// laravel_rewards::Rewards::earn(&user, "review").key("review:42").await?;
    /// laravel_rewards::Rewards::earn(&user, "review").key("review:42").await?; // the same entry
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
        if self.permille <= 0 {
            return Err(Error::invalid(
                "the multiplier is 0 or less, to a thousandth: give .multiplier(..) a number above 0, such as 2.0 for double points",
            )
            .into());
        }
        let program = laravel::resolve::<Program>().await?;
        locked(&self.owner, async |account| {
            if let Some(entry) = keyed(account, self.key.as_deref(), EntryKind::Earned).await? {
                return Ok(Some(entry));
            }
            let rule = program
                .rules
                .get(&self.rule)
                .ok_or_else(|| Error::UnknownRule {
                    rule: self.rule.clone(),
                })?;
            let permille = crate::tiers::tier(account, &program)
                .await?
                .map_or(1_000, |tier| tier.permille);
            let numerator = i128::from(base(rule, self.spend)?)
                .checked_mul(i128::from(permille) * i128::from(self.permille))
                .ok_or_else(|| Error::invalid("the points are more than a balance can hold"))?;
            let mut points = round_points(numerator, 1_000_000, RewardsConfig::current().rounding)?;
            if let Some((cap, period)) = rule.cap {
                let zone = rule.zone()?;
                let mut counted = LedgerEntry::query().filter(
                    LedgerEntry::account_id.eq(account.id)
                        & LedgerEntry::kind.eq(EntryKind::Earned)
                        & LedgerEntry::reason.eq(rule.name.as_str()),
                );
                let now = laravel::now().timestamp();
                if let Some(start) = period.start(now, &zone) {
                    counted = counted.filter(LedgerEntry::created_at.ge(start));
                }
                let left = cap - counted.sum::<i64>(LedgerEntry::points).await?.unwrap_or(0);
                if left <= 0 {
                    let resets_at = match period {
                        Period::Days(days) => counted
                            .min::<Timestamp>(LedgerEntry::created_at)
                            .await?
                            .map(|oldest| oldest.plus(i64::from(days).days())),
                        _ => period.end(now, &zone),
                    };
                    return Err(Error::CapReached {
                        rule: rule.name.clone(),
                        resets_at,
                        timezone: zone.iana_name().unwrap_or(&rule.timezone).to_owned(),
                    }
                    .into());
                }
                points = points.min(left);
            }
            if points == 0 {
                return Ok(None);
            }
            let mut posting = Posting::new(EntryKind::Earned, points);
            posting.reason = Some(rule.name.clone());
            posting.metadata = self.metadata;
            posting.key = self.key;
            posting.spend = self
                .spend
                .filter(|_| matches!(rule.earns, Earns::Per { .. }));
            earned(account, posting).await.map(Some)
        })
        .await
    }
}

impl IntoFuture for PendingEarn {
    type Output = laravel::Result<Option<LedgerEntry>>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.post())
    }
}

/// The points `rule` gives for `spend`, before the multipliers.
fn base(rule: &Rule, spend: Option<Money>) -> Result<i64, Error> {
    let (amount, points) = match rule.earns {
        Earns::Fixed(points) => return Ok(points),
        Earns::Per { amount, points } => (amount, points),
    };
    let Some(spend) = spend else {
        return Err(Error::invalid(format!(
            "the rule `{}` gives points per {amount} spent: give the amount with .spend(..)",
            rule.name
        )));
    };
    if spend.currency != amount.currency {
        return Err(Error::WrongCurrency {
            rule: rule.name.clone(),
            expected: amount.currency.code().to_owned(),
            given: spend.currency.code().to_owned(),
        });
    }
    if spend.is_negative() {
        return Err(Error::invalid(format!(
            "a spend of {spend} can't earn points: give what was spent, and take points back with Rewards::reverse()"
        )));
    }
    points
        .checked_mul(spend.amount / amount.amount)
        .ok_or_else(|| {
            Error::invalid(format!(
                "a spend of {spend} earns more points than a balance can hold"
            ))
        })
}

/// `numerator / denominator`, a positive denominator, as a whole number of points, rounded as
/// `rounding` says.
pub(crate) fn round_points(
    numerator: i128,
    denominator: i128,
    rounding: Rounding,
) -> Result<i64, Error> {
    let floor = numerator.div_euclid(denominator);
    let rest = numerator.rem_euclid(denominator);
    let positive = numerator > 0;
    let twice = rest * 2;
    let up = rest != 0
        && match rounding {
            Rounding::Unnecessary => {
                return Err(Error::config(
                    "REWARDS_ROUNDING",
                    "is `unnecessary`, and points don't always come out whole: give a mode such as `down`",
                ));
            }
            Rounding::Up => positive,
            Rounding::Down => !positive,
            Rounding::Ceiling => true,
            Rounding::Floor => false,
            _ if twice != denominator => twice > denominator,
            Rounding::HalfUp => positive,
            Rounding::HalfDown => !positive,
            Rounding::HalfCeiling => true,
            Rounding::HalfFloor => false,
            Rounding::HalfEven => floor % 2 != 0,
        };
    i64::try_from(floor + i128::from(up))
        .map_err(|_| Error::invalid("the points are more than a balance can hold"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounds_points_once_as_the_mode_says() {
        let round = |numerator, rounding| round_points(numerator, 1_000, rounding).unwrap();
        // 12.5 and -12.5 points...
        assert_eq!(round(12_500, Rounding::Down), 12);
        assert_eq!(round(12_500, Rounding::Up), 13);
        assert_eq!(round(12_500, Rounding::HalfUp), 13);
        assert_eq!(round(12_500, Rounding::HalfDown), 12);
        assert_eq!(round(12_500, Rounding::HalfEven), 12);
        assert_eq!(round(13_500, Rounding::HalfEven), 14);
        assert_eq!(round(12_501, Rounding::HalfDown), 13);
        assert_eq!(round(-12_500, Rounding::Down), -12);
        assert_eq!(round(-12_500, Rounding::Floor), -13);
        assert_eq!(round(-12_500, Rounding::HalfUp), -13);
        assert_eq!(round(-12_500, Rounding::HalfCeiling), -12);
        assert_eq!(round(12_000, Rounding::Unnecessary), 12);
        assert!(matches!(
            round_points(12_500, 1_000, Rounding::Unnecessary),
            Err(Error::Config { .. })
        ));
    }
}
