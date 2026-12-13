use laravel::time::tz::TimeZone;
use laravel::time::{Dates, Timestamp, ToSpan};
use laravel_currency::Money;

/// A way to earn points, registered on the provider and earned by name with
/// `Rewards::earn(&user, "purchase")`: fixed points, or points per amount spent, with an
/// optional cap per period.
///
/// ```
/// use laravel_currency::Money;
/// use laravel_rewards::{Period, Rule, RewardsServiceProvider};
///
/// # fn main() -> Result<(), laravel_currency::Error> {
/// let provider = RewardsServiceProvider::new()
///     .rule(Rule::new("signup").points(100).cap(1, Period::Lifetime))
///     .rule(Rule::new("purchase").per(Money::of_minor(100, "USD")?, 1))
///     .rule(Rule::new("review").points(20).cap(3, Period::Month));
/// # Ok(()) }
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub(crate) name: String,
    pub(crate) earns: Earns,
    /// At most this many points in each period.
    pub(crate) cap: Option<(i64, Period)>,
}

/// What a rule gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Earns {
    /// The same points each time.
    Fixed(i64),
    /// `points` for each whole `amount` spent, rounded as `REWARDS_ROUNDING` says.
    Per { amount: Money, points: i64 },
}

impl Rule {
    /// The rule `name`, which `Rewards::earn` names. Give it points with
    /// [`points`](Self::points) or [`per`](Self::per).
    ///
    /// ```
    /// let rule = laravel_rewards::Rule::new("signup").points(100);
    /// ```
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            earns: Earns::Fixed(0),
            cap: None,
        }
    }

    /// Give `points` each time it's earned.
    ///
    /// ```
    /// let rule = laravel_rewards::Rule::new("review").points(20);
    /// ```
    #[must_use]
    pub fn points(mut self, points: i64) -> Self {
        self.earns = Earns::Fixed(points);
        self
    }

    /// Give `points` for each `amount` of a spend, which `Rewards::earn(..).spend(..)` gives:
    /// 1 point per dollar is `.per(Money::of_minor(100, "USD")?, 1)`.
    ///
    /// ```
    /// use laravel_currency::Money;
    ///
    /// # fn main() -> Result<(), laravel_currency::Error> {
    /// let rule = laravel_rewards::Rule::new("purchase").per(Money::of_minor(1000, "EUR")?, 15);
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn per(mut self, amount: Money, points: i64) -> Self {
        self.earns = Earns::Per { amount, points };
        self
    }

    /// Give at most `points` in each `period`: earning past it gives what's left, then fails
    /// with `Error::CapReached`, whose `resets_at` is when it gives again.
    ///
    /// ```
    /// use laravel_rewards::{Period, Rule};
    ///
    /// let rule = Rule::new("check_in").points(10).cap(10, Period::Day);
    /// ```
    #[must_use]
    pub fn cap(mut self, points: i64, period: Period) -> Self {
        self.cap = Some((points, period));
        self
    }

    /// The rule's name.
    ///
    /// ```
    /// assert_eq!(laravel_rewards::Rule::new("signup").name(), "signup");
    /// ```
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }
}

/// A span of time a cap or a tier counts points in: a calendar day, week (from Monday), month or
/// year in UTC, the rolling last `Days(n)`, or all time.
///
/// ```
/// use laravel_rewards::Period;
///
/// let caps = [Period::Day, Period::Week, Period::Month, Period::Year, Period::Days(90), Period::Lifetime];
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Period {
    Day,
    Week,
    Month,
    Year,
    /// The last `n` days, up to now.
    Days(u32),
    Lifetime,
}

impl Period {
    /// When the period that holds `at` starts, or `None` for all time.
    pub(crate) fn start(self, at: Timestamp) -> Option<Timestamp> {
        let day = at.to_zoned_datetime(TimeZone::UTC).date();
        let first = match self {
            Self::Day => day,
            Self::Week => day.minus(i64::from(day.weekday().to_monday_zero_offset()).days()),
            Self::Month => day.first_of_month(),
            Self::Year => day.first_of_year(),
            Self::Days(days) => return Some(at.minus(i64::from(days).days())),
            Self::Lifetime => return None,
        };
        first
            .to_zoned_datetime(TimeZone::UTC)
            .ok()
            .map(|start| start.timestamp())
    }

    /// When the calendar period that holds `at` ends, or `None` for a rolling window and all
    /// time.
    pub(crate) fn end(self, at: Timestamp) -> Option<Timestamp> {
        let length = match self {
            Self::Day => 1.day(),
            Self::Week => 1.week(),
            Self::Month => 1.month(),
            Self::Year => 1.year(),
            Self::Days(_) | Self::Lifetime => return None,
        };
        self.start(at).map(|start| start.plus(length))
    }

    /// The last window that counts points earned at `at`, from and until when: the days from
    /// `at`, or the calendar period that holds it, or `None` for all time.
    pub(crate) fn last_window(self, at: Timestamp) -> Option<(Timestamp, Timestamp)> {
        match self {
            Self::Days(days) => Some((at, at.plus(i64::from(days).days()))),
            _ => self.start(at).zip(self.end(at)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periods_start_and_end_on_the_calendar_in_utc_or_roll() {
        // A Wednesday...
        let at: Timestamp = "2026-07-15T13:45:00Z".parse().unwrap();
        let start = |period: Period| period.start(at).map(|start| start.to_string());
        let end = |period: Period| period.end(at).map(|end| end.to_string());
        assert_eq!(start(Period::Day).as_deref(), Some("2026-07-15T00:00:00Z"));
        assert_eq!(start(Period::Week).as_deref(), Some("2026-07-13T00:00:00Z"));
        assert_eq!(
            start(Period::Month).as_deref(),
            Some("2026-07-01T00:00:00Z")
        );
        assert_eq!(start(Period::Year).as_deref(), Some("2026-01-01T00:00:00Z"));
        assert_eq!(
            start(Period::Days(30)).as_deref(),
            Some("2026-06-15T13:45:00Z")
        );
        assert_eq!(start(Period::Lifetime), None);

        assert_eq!(end(Period::Day).as_deref(), Some("2026-07-16T00:00:00Z"));
        assert_eq!(end(Period::Week).as_deref(), Some("2026-07-20T00:00:00Z"));
        assert_eq!(end(Period::Month).as_deref(), Some("2026-08-01T00:00:00Z"));
        assert_eq!(end(Period::Year).as_deref(), Some("2027-01-01T00:00:00Z"));
        assert_eq!(end(Period::Days(30)), None, "it rolls on its oldest entry");
        assert_eq!(end(Period::Lifetime), None);

        let window = |period: Period| {
            period
                .last_window(at)
                .map(|(from, until)| (from.to_string(), until.to_string()))
        };
        let both = |from: &str, until: &str| Some((from.to_owned(), until.to_owned()));
        assert_eq!(
            window(Period::Month),
            both("2026-07-01T00:00:00Z", "2026-08-01T00:00:00Z")
        );
        assert_eq!(
            window(Period::Days(30)),
            both("2026-07-15T13:45:00Z", "2026-08-14T13:45:00Z")
        );
        assert_eq!(window(Period::Lifetime), None);
    }
}
