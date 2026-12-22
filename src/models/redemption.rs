use laravel::model::model;
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

/// Where a redemption is: its points held until the reward is handed over, or given back.
///
/// ```
/// use laravel_rewards::RedemptionStatus;
///
/// assert_eq!(RedemptionStatus::default(), RedemptionStatus::Held);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RedemptionStatus {
    /// Its points are spent, and the reward isn't handed over yet.
    #[default]
    Held,
    /// The reward was handed over.
    Fulfilled,
    /// The reward couldn't be handed over, and its points went back.
    Released,
}

/// Points spent on a reward: held when it's redeemed, then fulfilled, or released to give
/// them back. A coupon's code is unique, and used once.
///
/// ```no_run
/// # async fn example(account: laravel_rewards::PointsAccount) -> laravel::Result<()> {
/// use laravel_rewards::{Redemption, RedemptionStatus};
///
/// let waiting = Redemption::query()
///     .filter(
///         Redemption::account_id.eq(account.id)
///             & Redemption::organization_id.eq(account.organization_id)
///             & Redemption::status.eq(RedemptionStatus::Held),
///     )
///     .get()
///     .await?;
/// # Ok(()) }
/// ```
#[cfg_attr(
    feature = "organization",
    laravel_organization::belongs_to_organization
)]
#[model(table = "rewards_redemptions")]
#[non_exhaustive]
pub struct Redemption {
    pub id: i64,
    pub account_id: i64,
    /// Its account's organization, `0` outside one.
    pub organization_id: i64,
    pub reward_id: i64,
    /// The points it took.
    pub points: i64,
    #[default]
    pub status: RedemptionStatus,
    /// The coupon's code, such as `K7Q2-M9XA`, for a coupon.
    pub code: Option<String>,
    pub fulfilled_at: Option<Timestamp>,
    pub released_at: Option<Timestamp>,
    /// When the coupon was used.
    pub used_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
