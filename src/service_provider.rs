use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::foundation::ServiceProvider;
use laravel::http::{IntoResponse, Json};

use crate::rules::Earns;
use crate::{Error, Period, RewardsConfig, Rule, Tier};

laravel::db::migrations!(pub(crate) fn migrations = "database/migrations");

/// Something a builder method of the provider's registers, such as a fulfilment or a listener.
pub(crate) type Hook = Arc<dyn Fn(&mut Registrar) + Send + Sync>;

/// Registers rewards: the `rewards_*` migrations, the rules and tiers, the hourly
/// `rewards:expire` and daily `rewards:tiers` commands, and renders the package's refusals as
/// JSON for a request that expects it. Booting fails, with an error that names what to fix, for
/// settings out of range and for rules or tiers that can't work.
///
/// ```no_run
/// use laravel::Application;
/// use laravel_rewards::prelude::*;
///
/// let app = Application::configure().with_providers(|providers| {
///     providers.add(
///         RewardsServiceProvider::new()
///             .rule(Rule::new("signup").points(100).cap(1, Period::Lifetime))
///             .tier(Tier::new("gold", 5_000).multiplier(1.5).perk("free_shipping")),
///     );
/// });
/// # let _ = app;
/// ```
#[derive(Clone, Default)]
pub struct RewardsServiceProvider {
    rules: BTreeMap<String, Rule>,
    tiers: Vec<Tier>,
    tier_period: Option<Period>,
    pub(crate) hooks: Vec<Hook>,
    pub(crate) fulfilments: crate::redemption::Fulfilments,
}

impl fmt::Debug for RewardsServiceProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RewardsServiceProvider")
            .field("rules", &self.rules)
            .field("tiers", &self.tiers)
            .field("tier_period", &self.tier_period)
            .finish_non_exhaustive()
    }
}

impl RewardsServiceProvider {
    /// The provider, with no rules and no tiers: `Rewards::award` and `Rewards::deduct` work
    /// without them.
    ///
    /// ```
    /// let provider = laravel_rewards::RewardsServiceProvider::new();
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Add `rule`, which `Rewards::earn(&user, rule_name)` earns, or replace the rule of its name.
    ///
    /// ```
    /// use laravel_rewards::{Period, RewardsServiceProvider, Rule};
    ///
    /// let provider = RewardsServiceProvider::new().rule(Rule::new("review").points(10).cap(50, Period::Day));
    /// ```
    #[must_use]
    pub fn rule(mut self, rule: Rule) -> Self {
        self.rules.insert(rule.name.clone(), rule);
        self
    }

    /// Add `tier`, in any order: an account stands in the highest it has earned the points of.
    ///
    /// ```
    /// use laravel_rewards::{RewardsServiceProvider, Tier};
    ///
    /// let provider = RewardsServiceProvider::new().tier(Tier::new("silver", 1_000).multiplier(1.25));
    /// ```
    #[must_use]
    pub fn tier(mut self, tier: Tier) -> Self {
        self.tiers.push(tier);
        self
    }

    /// Count the points that reach a tier over `period`: the last 365 days unless it's set.
    ///
    /// ```
    /// use laravel_rewards::{Period, RewardsServiceProvider};
    ///
    /// let provider = RewardsServiceProvider::new().tier_period(Period::Year);
    /// ```
    #[must_use]
    pub fn tier_period(mut self, period: Period) -> Self {
        self.tier_period = Some(period);
        self
    }

    fn program(&self) -> Program {
        let mut tiers = self.tiers.clone();
        tiers.sort_by_key(|tier| tier.points);
        Program {
            rules: self.rules.clone(),
            tiers,
            tier_period: self.tier_period.unwrap_or(Period::Days(365)),
        }
    }
}

/// The rules and tiers, as the provider was given them: a container instance, so
/// `laravel::resolve::<Program>()` reads them anywhere.
#[derive(Clone, Debug)]
pub(crate) struct Program {
    pub(crate) rules: BTreeMap<String, Rule>,
    /// Lowest first.
    pub(crate) tiers: Vec<Tier>,
    pub(crate) tier_period: Period,
}

impl Program {
    /// The tier named `name`.
    pub(crate) fn tier(&self, name: &str) -> Option<&Tier> {
        self.tiers.iter().find(|tier| tier.name == name)
    }

    /// The error that names the rule or tier that can't work, if any.
    fn check(&self) -> Result<(), Error> {
        for rule in self.rules.values() {
            let setting = format!("Rule::new({:?})", rule.name);
            let (points, per) = match rule.earns {
                Earns::Fixed(points) => (points, None),
                Earns::Per { amount, points } => (points, Some(amount)),
            };
            if points <= 0 {
                return Err(Error::config(
                    &setting,
                    format!(
                        "gives {points} points: give it .points(n) or .per(amount, n) with n above 0"
                    ),
                ));
            }
            if per.is_some_and(|amount| amount.amount <= 0) {
                return Err(Error::config(
                    &setting,
                    "gives points per an amount of 0 or less: give .per() an amount above 0",
                ));
            }
            if let Some((cap, _)) = rule.cap.filter(|(cap, _)| *cap <= 0) {
                return Err(Error::config(
                    &setting,
                    format!("is capped at {cap} points: give .cap() a number above 0, or no cap"),
                ));
            }
            rule.zone()?;
        }
        let (mut names, mut points) = (BTreeSet::new(), BTreeSet::new());
        for tier in &self.tiers {
            let setting = format!("Tier::new({:?}, {})", tier.name, tier.points);
            if !names.insert(&tier.name) {
                return Err(Error::config(
                    &setting,
                    "names a tier twice: give each tier a name of its own",
                ));
            }
            if tier.points < 0 || !points.insert(tier.points) {
                return Err(Error::config(
                    &setting,
                    "isn't the only tier at its points: give each tier a different number of points, 0 or more",
                ));
            }
            if tier.permille <= 0 {
                return Err(Error::config(
                    &setting,
                    "multiplies points by 0 or less: give .multiplier() a number above 0, such as 1.25",
                ));
            }
        }
        Ok(())
    }
}

impl ServiceProvider for RewardsServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.migrations().add(migrations());
        app.instance(self.program());
        app.instance(self.fulfilments.clone());
        // A refusal tells a JSON client what it is and why, in plain words, and leaves the
        // developer's message, which names the calls to make, to the log...
        app.errors().render(|refusal: &Error, request, status| {
            if status.is_server_error() {
                return None;
            }
            tracing::debug!(error = refusal.code(), "{refusal}");
            request
                .expects_json()
                .then(|| (status, Json(refusal.body())).into_response())
        });
        crate::console::register(app);
        for hook in &self.hooks {
            hook(app);
        }
    }

    async fn boot(&self, app: &Container) -> laravel::Result<()> {
        app.config().section::<RewardsConfig>().check()?;
        app.resolve::<Program>().await?.check()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use laravel_currency::Money;

    use super::*;

    fn check(provider: RewardsServiceProvider) -> Result<(), String> {
        provider
            .program()
            .check()
            .map_err(|error| error.to_string())
    }

    #[test]
    fn boot_refuses_rules_and_tiers_that_cant_work() {
        let usd = |minor| Money::of_minor(minor, "USD").unwrap();
        let ok = RewardsServiceProvider::new()
            .rule(Rule::new("signup").points(100).cap(1, Period::Lifetime))
            .rule(Rule::new("purchase").per(usd(100), 1))
            .tier(Tier::new("gold", 5_000).multiplier(1.5))
            .tier(Tier::new("silver", 1_000));
        assert_eq!(check(ok.clone()), Ok(()));
        assert_eq!(ok.program().tiers[0].name, "silver");

        for (provider, says) in [
            (
                RewardsServiceProvider::new().rule(Rule::new("review")),
                "gives 0 points",
            ),
            (
                RewardsServiceProvider::new().rule(Rule::new("buy").per(usd(0), 1)),
                "per an amount",
            ),
            (
                RewardsServiceProvider::new().rule(Rule::new("day").points(5).cap(0, Period::Day)),
                "capped at 0",
            ),
            (
                RewardsServiceProvider::new().rule(
                    Rule::new("day")
                        .points(5)
                        .cap(5, Period::Day)
                        .in_timezone("America/NewYork"),
                ),
                "an IANA name such as",
            ),
            (
                ok.clone().tier(Tier::new("gold", 9_000)),
                "names a tier twice",
            ),
            (
                ok.clone().tier(Tier::new("bronze", 1_000)),
                "different number of points",
            ),
            (
                ok.tier(Tier::new("lead", 10).multiplier(0.0)),
                "multiplies points by 0",
            ),
        ] {
            let error = check(provider).unwrap_err();
            assert!(error.contains(says), "{error}");
        }
    }
}
