use laravel::time::civil::Date;
use laravel::time::tz::TimeZone;
use laravel::time::{Dates, Span, Timestamp, ToSpan};
use laravel_currency::Money;

use crate::Error;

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
    /// The IANA time zone the cap's calendar periods start at midnight in.
    pub(crate) timezone: String,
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
            timezone: "UTC".to_owned(),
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

    /// Count the cap's `Day`, `Week`, `Month` and `Year` from midnight in `timezone`, an IANA
    /// name such as `"America/New_York"`, instead of in UTC, the default: a shop's day cap
    /// rolls over on the shop's own day, 23 or 25 hours long when the clocks change. `Days(n)`
    /// and `Lifetime` count the same in any zone. `CapReached` names the zone, and booting fails
    /// for a name the time zone database doesn't have.
    ///
    /// ```
    /// use laravel_rewards::{Period, Rule};
    ///
    /// let rule = Rule::new("coffee").points(10).cap(10, Period::Day).in_timezone("America/New_York");
    /// ```
    #[must_use]
    pub fn in_timezone(mut self, timezone: impl Into<String>) -> Self {
        self.timezone = timezone.into();
        self
    }

    /// The time zone of [`in_timezone`](Self::in_timezone), or the error naming the rule.
    pub(crate) fn zone(&self) -> Result<TimeZone, Error> {
        TimeZone::get(&self.timezone).map_err(|_| {
            Error::config(
                &format!("Rule::new({:?})", self.name),
                format!(
                    "is in the time zone `{}`, which the time zone database doesn't have: give .in_timezone() an IANA name such as \"America/New_York\"",
                    self.timezone
                ),
            )
        })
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
/// year, from midnight in UTC or a cap's [`in_timezone`](Rule::in_timezone), the rolling last
/// `Days(n)`, or all time.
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
    /// When the period that holds `at` starts, a calendar period at its first midnight in `zone`,
    /// or `None` for all time.
    pub(crate) fn start(self, at: Timestamp, zone: &TimeZone) -> Option<Timestamp> {
        match self {
            Self::Days(days) => Some(at.minus(i64::from(days).days())),
            _ => midnight(self.calendar(at, zone)?.0, zone),
        }
    }

    /// When the calendar period that holds `at` in `zone` ends, or `None` for a rolling window
    /// and all time.
    pub(crate) fn end(self, at: Timestamp, zone: &TimeZone) -> Option<Timestamp> {
        let (first, length) = self.calendar(at, zone)?;
        midnight(first.plus(length), zone)
    }

    /// The last window that counts points earned at `at`, from and until when: the days from
    /// `at`, or the calendar period that holds it in `zone`, or `None` for all time.
    pub(crate) fn last_window(
        self,
        at: Timestamp,
        zone: &TimeZone,
    ) -> Option<(Timestamp, Timestamp)> {
        match self {
            Self::Days(days) => Some((at, at.plus(i64::from(days).days()))),
            _ => self.start(at, zone).zip(self.end(at, zone)),
        }
    }

    /// The first day of the calendar period that holds `at` in `zone`, and how long it lasts, or
    /// `None` for a rolling window and all time.
    fn calendar(self, at: Timestamp, zone: &TimeZone) -> Option<(Date, Span)> {
        let day = at.to_zoned_datetime(zone.clone()).date();
        Some(match self {
            Self::Day => (day, 1.day()),
            Self::Week => (
                day.minus(i64::from(day.weekday().to_monday_zero_offset()).days()),
                1.week(),
            ),
            Self::Month => (day.first_of_month(), 1.month()),
            Self::Year => (day.first_of_year(), 1.year()),
            Self::Days(_) | Self::Lifetime => return None,
        })
    }
}

/// When `day` starts in `zone`: midnight, or the first time after it the clocks show.
fn midnight(day: Date, zone: &TimeZone) -> Option<Timestamp> {
    day.to_zoned_datetime(zone.clone())
        .ok()
        .map(|start| start.timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn periods_start_and_end_on_the_calendar_in_utc_or_roll() {
        // A Wednesday...
        let at: Timestamp = "2026-07-15T13:45:00Z".parse().unwrap();
        let start = |period: Period| {
            period
                .start(at, &TimeZone::UTC)
                .map(|start| start.to_string())
        };
        let end = |period: Period| period.end(at, &TimeZone::UTC).map(|end| end.to_string());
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
                .last_window(at, &TimeZone::UTC)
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

    #[test]
    fn calendar_periods_start_at_local_midnight_across_the_clock_changes() {
        let zone = TimeZone::get("America/New_York").unwrap();
        let bounds = |at: &str, period: Period| {
            let at: Timestamp = at.parse().unwrap();
            let start = period.start(at, &zone).unwrap().to_string();
            (start, period.end(at, &zone).map(|end| end.to_string()))
        };
        let both = |from: &str, until: &str| (from.to_owned(), Some(until.to_owned()));

        // 10 pm on 15 July in New York is the 16th in UTC...
        assert_eq!(
            bounds("2026-07-16T02:00:00Z", Period::Day),
            both("2026-07-15T04:00:00Z", "2026-07-16T04:00:00Z")
        );
        // The clocks go forward on Sunday 8 March, a day of 23 hours, and back on Sunday 1
        // November, a day of 25...
        assert_eq!(
            bounds("2026-03-08T12:00:00Z", Period::Day),
            both("2026-03-08T05:00:00Z", "2026-03-09T04:00:00Z")
        );
        assert_eq!(
            bounds("2026-03-08T12:00:00Z", Period::Week),
            both("2026-03-02T05:00:00Z", "2026-03-09T04:00:00Z")
        );
        assert_eq!(
            bounds("2026-03-08T12:00:00Z", Period::Month),
            both("2026-03-01T05:00:00Z", "2026-04-01T04:00:00Z")
        );
        assert_eq!(
            bounds("2026-11-01T12:00:00Z", Period::Day),
            both("2026-11-01T04:00:00Z", "2026-11-02T05:00:00Z")
        );
        assert_eq!(
            bounds("2026-11-01T12:00:00Z", Period::Year),
            both("2026-01-01T05:00:00Z", "2027-01-01T05:00:00Z")
        );
        // A rolling window is the same in any zone.
        assert_eq!(
            bounds("2026-11-01T12:00:00Z", Period::Days(7)),
            ("2026-10-25T12:00:00Z".to_owned(), None)
        );
    }
}
