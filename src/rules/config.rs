use std::str::FromStr;

use laravel::config::{Env, Section};
use laravel::time::{Dates, Timestamp, ToSpan};
use laravel_currency::Rounding;
use serde::{Deserialize, Serialize};

use crate::Error;

/// The package's settings, read from the environment when the application starts:
///
/// | Variable | Default | What it sets |
/// | --- | --- | --- |
/// | `REWARDS_EXPIRE_AFTER_DAYS` | `365` | How long earned points last; `0` for never |
/// | `REWARDS_EXPIRY_WARNING_DAYS` | `14` | How long before points expire the customer is told; `0` for never |
/// | `REWARDS_ROUNDING` | `down` | How a spend's points round, such as `down`, `half_up` or `half_even` |
/// | `REWARDS_REVERSAL` | `allow_negative` | What a refund does when its points are spent: `allow_negative` or `up_to_balance` |
/// | `REWARDS_TIER_GRACE_DAYS` | `30` | How long a customer keeps a tier they no longer qualify for |
///
/// Or set them in code:
///
/// ```no_run
/// use laravel::Application;
/// use laravel_rewards::{Reversal, RewardsConfig};
///
/// let app = Application::configure().with_config(|config, _| {
///     let rewards = config.section_mut::<RewardsConfig>();
///     rewards.expire_after_days = 730;
///     rewards.reversal = Reversal::UpToBalance;
/// });
/// # let _ = app;
/// ```
#[derive(Clone, Debug, Section)]
#[non_exhaustive]
pub struct RewardsConfig {
    /// How many days earned points last, `0` for never.
    #[env("REWARDS_EXPIRE_AFTER_DAYS", default = 365)]
    pub expire_after_days: i64,
    /// How many days before points expire the customer is told, `0` for never.
    #[env("REWARDS_EXPIRY_WARNING_DAYS", default = 14)]
    pub expiry_warning_days: i64,
    /// How the points of a spend round.
    #[env(with = rounding, default = Rounding::Down)]
    pub rounding: Rounding,
    /// What a refund does when the points it takes back are spent.
    #[env("REWARDS_REVERSAL", default = Reversal::AllowNegative)]
    pub reversal: Reversal,
    /// How many days a customer keeps a tier after they stop qualifying for it.
    #[env("REWARDS_TIER_GRACE_DAYS", default = 30)]
    pub tier_grace_days: i64,
}

impl RewardsConfig {
    pub(crate) fn current() -> Self {
        laravel::config().section::<Self>().clone()
    }

    /// When points earned at `at` expire, or `None` when points last forever.
    pub(crate) fn expires_at(&self, at: Timestamp) -> Option<Timestamp> {
        (self.expire_after_days > 0).then(|| at.plus(self.expire_after_days.days()))
    }

    /// The error that names the setting that's out of range, if any.
    pub(crate) fn check(&self) -> Result<(), Error> {
        for (setting, days, most) in [
            ("REWARDS_EXPIRE_AFTER_DAYS", self.expire_after_days, 36_500),
            (
                "REWARDS_EXPIRY_WARNING_DAYS",
                self.expiry_warning_days,
                3_650,
            ),
            ("REWARDS_TIER_GRACE_DAYS", self.tier_grace_days, 3_650),
        ] {
            if !(0..=most).contains(&days) {
                return Err(Error::config(
                    setting,
                    format!("is {days}: give a number of days from 0 to {most}"),
                ));
            }
        }
        Ok(())
    }
}

/// What a refund does when the points it takes back are spent already. The default,
/// `AllowNegative`, takes them all, and the balance goes below zero until the customer earns
/// again: the only way a balance goes negative. `UpToBalance` takes no more than the account can
/// spend, and forgives the rest.
///
/// ```
/// use laravel_rewards::Reversal;
///
/// assert_eq!(Reversal::default(), Reversal::AllowNegative);
/// assert_eq!("up_to_balance".parse(), Ok(Reversal::UpToBalance));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Reversal {
    /// Take back every point, even below zero.
    #[default]
    AllowNegative,
    /// Take back what the account can spend, and no more.
    UpToBalance,
}

impl FromStr for Reversal {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        named(text).ok_or("give `allow_negative` or `up_to_balance`")
    }
}

/// The value of a snake-case enum named `text`, in any case.
fn named<T: serde::de::DeserializeOwned>(text: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(text.trim().to_lowercase())).ok()
}

fn rounding(env: &Env) -> Option<Rounding> {
    env.get::<Mode>("REWARDS_ROUNDING").map(|mode| mode.0)
}

/// A rounding mode as the environment names it, which `Rounding` itself doesn't parse.
struct Mode(Rounding);

impl FromStr for Mode {
    type Err = &'static str;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        named(text)
            .map(Self)
            .ok_or("give a rounding mode such as `down`, `half_up`, `half_even` or `up`")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_modes_and_refuses_days_out_of_range() {
        assert_eq!(
            " Half_Even ".parse::<Mode>().map(|mode| mode.0),
            Ok(Rounding::HalfEven)
        );
        assert!("nearest".parse::<Mode>().is_err());
        assert!("forgive".parse::<Reversal>().is_err());

        let config = RewardsConfig {
            expire_after_days: 0,
            expiry_warning_days: 14,
            rounding: Rounding::Down,
            reversal: Reversal::AllowNegative,
            tier_grace_days: -1,
        };
        let at: Timestamp = "2026-03-01T00:00:00Z".parse().unwrap();
        assert_eq!(config.expires_at(at), None, "0 days lasts forever");
        assert!(matches!(
            config.check(),
            Err(Error::Config { setting, .. }) if setting == "REWARDS_TIER_GRACE_DAYS"
        ));
    }
}
