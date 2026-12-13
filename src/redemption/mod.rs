//! Step 4 (redemption): `Reward::make`, `Rewards::redeem`, `use_coupon`, `fulfil` and
//! `release`, the `Fulfils` hook and the built-in `Fulfilment`s.

mod fulfils;
mod redeem;
mod reward;

pub(crate) use fulfils::Fulfilments;
pub use fulfils::{Coupon, Credit, Fulfilment, Fulfils};
pub use redeem::PendingRedemption;
pub use reward::PendingReward;
