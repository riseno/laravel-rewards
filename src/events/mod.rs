//! What the package dispatches. Each is dispatched inside the transaction that made it so, and
//! its listeners run once that commits, never for one that rolled back.

use laravel::event::Event;
use laravel::time::Timestamp;

use crate::{LedgerEntry, PointsAccount, Redemption, Reward};

/// Points were awarded or earned by a rule.
///
/// ```no_run
/// use laravel::event::{Event, listener};
/// use laravel_rewards::PointsEarned;
///
/// #[listener]
/// pub async fn celebrate(event: Event<PointsEarned>) -> laravel::Result<()> {
///     println!("+{} points, {} now", event.entry.points, event.account.balance);
///     Ok(())
/// }
/// ```
#[derive(Clone, Debug, Event)]
#[non_exhaustive]
pub struct PointsEarned {
    /// The account after it.
    pub account: PointsAccount,
    pub entry: LedgerEntry,
}

/// Points were deducted by hand.
///
/// ```no_run
/// use laravel::event::{Event, listener};
/// use laravel_rewards::PointsSpent;
///
/// #[listener]
/// pub async fn log_spend(event: Event<PointsSpent>) -> laravel::Result<()> {
///     println!("{} points spent", -event.entry.points);
///     Ok(())
/// }
/// ```
#[derive(Clone, Debug, Event)]
#[non_exhaustive]
pub struct PointsSpent {
    /// The account after it.
    pub account: PointsAccount,
    pub entry: LedgerEntry,
}

/// Points reached their expiry unspent, and the entry took them out.
///
/// ```no_run
/// use laravel::event::{Event, listener};
/// use laravel_rewards::PointsExpired;
///
/// #[listener]
/// pub async fn log_expiry(event: Event<PointsExpired>) -> laravel::Result<()> {
///     println!("{} points expired", -event.entry.points);
///     Ok(())
/// }
/// ```
#[derive(Clone, Debug, Event)]
#[non_exhaustive]
pub struct PointsExpired {
    /// The account after it.
    pub account: PointsAccount,
    pub entry: LedgerEntry,
}

/// A refund took back points it had earned.
///
/// ```no_run
/// use laravel::event::{Event, listener};
/// use laravel_rewards::PointsReversed;
///
/// #[listener]
/// pub async fn log_reversal(event: Event<PointsReversed>) -> laravel::Result<()> {
///     println!("{} points taken back, {} left", -event.entry.points, event.account.balance);
///     Ok(())
/// }
/// ```
#[derive(Clone, Debug, Event)]
#[non_exhaustive]
pub struct PointsReversed {
    /// The account after it, whose balance may be below zero under `Reversal::AllowNegative`.
    pub account: PointsAccount,
    pub entry: LedgerEntry,
}

/// Some of an account's points expire within `REWARDS_EXPIRY_WARNING_DAYS`: dispatched once for
/// them, by `rewards:expire`.
///
/// ```no_run
/// use laravel::event::{Event, listener};
/// use laravel_rewards::PointsExpiringSoon;
///
/// #[listener]
/// pub async fn remind(event: Event<PointsExpiringSoon>) -> laravel::Result<()> {
///     println!("{} points expire at {}", event.points, event.expires_at);
///     Ok(())
/// }
/// ```
#[derive(Clone, Debug, Event)]
#[non_exhaustive]
pub struct PointsExpiringSoon {
    pub account: PointsAccount,
    /// How many expire.
    pub points: i64,
    /// When the first of them expire.
    pub expires_at: Timestamp,
}

/// An account moved up or down a tier.
///
/// ```no_run
/// use laravel::event::{Event, listener};
/// use laravel_rewards::TierChanged;
///
/// #[listener]
/// pub async fn congratulate(event: Event<TierChanged>) -> laravel::Result<()> {
///     println!("{:?} to {:?}", event.from, event.to);
///     Ok(())
/// }
/// ```
#[derive(Clone, Debug, Event)]
#[non_exhaustive]
pub struct TierChanged {
    /// The account after it.
    pub account: PointsAccount,
    /// The tier it was in, `None` below the lowest.
    pub from: Option<String>,
    /// The tier it's in now.
    pub to: Option<String>,
}

/// A reward was redeemed: its points are held, and its fulfilment ran.
///
/// ```no_run
/// use laravel::event::{Event, listener};
/// use laravel_rewards::RewardRedeemed;
///
/// #[listener]
/// pub async fn ship(event: Event<RewardRedeemed>) -> laravel::Result<()> {
///     println!("{} for {} points", event.reward.name, event.redemption.points);
///     Ok(())
/// }
/// ```
#[derive(Clone, Debug, Event)]
#[non_exhaustive]
pub struct RewardRedeemed {
    /// The account after it.
    pub account: PointsAccount,
    pub redemption: Redemption,
    pub reward: Reward,
}
