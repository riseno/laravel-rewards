#![doc = include_str!("../README.md")]

mod console;
mod error;
mod events;
mod integrations;
mod models;
mod notifications;
mod redemption;
mod rules;
mod service_provider;
pub mod testing;
mod tiers;

pub use error::{Error, RewardsError};
pub use events::{
    PointsEarned, PointsExpired, PointsExpiringSoon, PointsReversed, PointsSpent, RewardRedeemed,
    TierChanged,
};
pub use models::{
    EntryKind, HasPoints, LedgerEntry, OwnerKey, PendingPoints, PointsAccount, Redemption,
    RedemptionStatus, Reward, Rewards,
};
// Each later step's `pub` items reach the crate root through these, so none edits this file.
#[allow(unused_imports, reason = "step 5 (integration) fills it")]
pub use notifications::*;
#[allow(unused_imports, reason = "step 4 (redemption) fills it")]
pub use redemption::*;
#[allow(unused_imports, reason = "step 2 (earning) fills it")]
pub use rules::earn::*;
#[allow(unused_imports, reason = "step 2 (earning) fills it")]
pub use rules::reversal::*;
pub use rules::{Period, Reversal, RewardsConfig, Rule};
pub use service_provider::RewardsServiceProvider;
pub use tiers::Tier;

/// What most code needs: `use laravel_rewards::prelude::*;`, with laravel-currency's `Money`,
/// `Currency` and `Rounding` beside the package's own.
pub mod prelude {
    pub use crate::{
        EntryKind, Error, HasPoints, LedgerEntry, Period, PointsAccount, Redemption, Reversal,
        Reward, Rewards, RewardsError, RewardsServiceProvider, Rule, Tier,
    };
    pub use laravel_currency::{Currency, Money, Rounding};
}
