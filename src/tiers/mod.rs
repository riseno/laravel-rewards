//! Tiers: levels reached by points earned over a period, with a multiplier and perks.

mod standing;
mod tier;

pub(crate) use standing::{evaluate, tier};
pub use tier::Tier;
pub(crate) use tier::permille;
