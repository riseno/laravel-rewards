//! How points are earned and leave: the rules, the settings, expiry and reversal.

pub(crate) mod config;
pub(crate) mod earn;
pub(crate) mod expiry;
pub(crate) mod reversal;
mod rule;

pub use config::{Reversal, RewardsConfig};
pub(crate) use rule::Earns;
pub use rule::{Period, Rule};
