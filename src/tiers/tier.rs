/// A level an owner reaches by earning `points` over the provider's
/// [`tier_period`](crate::RewardsServiceProvider::tier_period), with a multiplier on what rules
/// give and perks the application checks with `user.has_perk(..)`.
///
/// ```
/// use laravel_rewards::{RewardsServiceProvider, Tier};
///
/// let provider = RewardsServiceProvider::new()
///     .tier(Tier::new("silver", 1_000).multiplier(1.25))
///     .tier(Tier::new("gold", 5_000).multiplier(1.5).perk("free_shipping"));
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Tier {
    /// The name the account keeps, such as `gold`.
    pub name: String,
    /// The points earned over the period that reach it.
    pub points: i64,
    /// What it gives, such as `free_shipping`.
    pub perks: Vec<String>,
    /// The multiplier in thousandths, so `1.25` is `1250`: exact for step 2's
    /// integer arithmetic.
    pub(crate) permille: i64,
}

impl Tier {
    /// The tier `name`, reached by earning `points`, with no multiplier and no perks.
    ///
    /// ```
    /// let silver = laravel_rewards::Tier::new("silver", 1_000);
    /// ```
    pub fn new(name: impl Into<String>, points: i64) -> Self {
        Self {
            name: name.into(),
            points,
            perks: Vec::new(),
            permille: 1_000,
        }
    }

    /// Multiply what rules give by `multiplier`, to a thousandth: `1.5` gives 15 for a rule's
    /// 10. Awards give exactly what they name.
    ///
    /// ```
    /// let gold = laravel_rewards::Tier::new("gold", 5_000).multiplier(1.5);
    /// ```
    #[must_use]
    pub fn multiplier(mut self, multiplier: f64) -> Self {
        self.permille = permille(multiplier);
        self
    }

    /// Give the perk `perk`, which `user.has_perk(perk)` checks. Perks aren't inherited: give
    /// each tier all of its own.
    ///
    /// ```
    /// let gold = laravel_rewards::Tier::new("gold", 5_000).perk("free_shipping").perk("lounge");
    /// ```
    #[must_use]
    pub fn perk(mut self, perk: impl Into<String>) -> Self {
        self.perks.push(perk.into());
        self
    }
}

/// `multiplier` in thousandths, which boot or the earn refuses unless it's above 0.
pub(crate) fn permille(multiplier: f64) -> i64 {
    // ponytail: an `as` cast saturates, and NaN is 0.
    (multiplier * 1_000.0).round() as i64
}
