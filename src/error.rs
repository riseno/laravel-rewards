use laravel::errors::Status;
use laravel::time::tz::TimeZone;
use laravel::time::{Dates, Timestamp};
use serde::Serialize;
use serde_json::{Value, json};

/// Why points, a reward or a setting were refused. Its `Display` is for the developer, and says
/// what to do next in code; [`message`](Self::message) is for the people the application serves,
/// in plain words, and [`code`](Self::code) names it for a client.
///
/// The package's async calls return a `laravel::Error` that carries it. Returned from a handler
/// with `?`, a refusal of what was asked (spending more points than there are, a coupon used
/// twice) answers `404`, `409` or `422`, and a setting that's wrong `500`. A request that expects
/// JSON gets `{"message": .., "error": .., ..}`: the plain message, the code, and the refusal's
/// fields, such as `balance` and `needed`, and the developer's message is logged at `debug`.
/// [`RewardsError`] checks which it is, and [`Error::from_laravel`] gets it back to match on its
/// fields:
///
/// ```no_run
/// use laravel_rewards::prelude::*;
///
/// # async fn example(user: impl HasPoints) -> laravel::Result<()> {
/// match Rewards::deduct(&user, 200).for_("donation").await {
///     Ok(entry) => { /* thank them */ }
///     Err(error) if error.is_not_enough_points() => { /* tell them how many more they need */ }
///     Err(error) => return Err(error),
/// }
/// # Ok(()) }
/// ```
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, Status, Serialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Error {
    /// Spending, deducting or redeeming needs more points than the account can spend now: its
    /// balance less what has expired. Nothing changed.
    #[error(
        "The account can spend {balance} points and this needs {needed}, so nothing changed: check user.points() first, or catch error.is_not_enough_points()"
    )]
    #[status(422)]
    NotEnoughPoints { balance: i64, needed: i64 },

    /// The rule has given all the points its cap allows in this period. Nothing changed.
    /// `resets_at` is when it gives again: the next calendar period's start, midnight in the
    /// rule's `timezone` (`UTC` unless `Rule::in_timezone` sets it), or as a rolling cap's oldest
    /// points leave it, and `None` for a lifetime cap.
    #[error(
        "The rule `{rule}` has given all its cap allows this period, so nothing changed: catch error.is_cap_reached(), or raise the cap with Rule::new(\"{rule}\").cap(..)"
    )]
    #[status(422)]
    CapReached {
        rule: String,
        resets_at: Option<Timestamp>,
        timezone: String,
    },

    /// No rule has the name given to `Rewards::earn`.
    #[error(
        "No rule is named `{rule}`: add it with RewardsServiceProvider::new().rule(Rule::new(\"{rule}\")..), or give exact points with Rewards::award()"
    )]
    #[status(500)]
    UnknownRule { rule: String },

    /// A spend is in a currency the rule doesn't earn in.
    #[error(
        "The rule `{rule}` gives points per {expected}, and the spend is in {given}: convert the amount to {expected} first, or add a rule per {given}"
    )]
    #[status(422)]
    WrongCurrency {
        rule: String,
        expected: String,
        given: String,
    },

    /// The reward has no stock left. Nothing was spent.
    #[error(
        "The reward `{reward}` is out of stock, so nothing was spent: raise its `stock`, or catch error.is_out_of_stock()"
    )]
    #[status(409)]
    OutOfStock { reward: String },

    /// The reward was taken out of the catalog. Nothing was spent.
    #[error(
        "The reward `{reward}` isn't active, so nothing was spent: set its `active` to true to offer it again"
    )]
    #[status(409)]
    RewardInactive { reward: String },

    /// The redemption was handed over already. Nothing changed.
    #[error(
        "Redemption {redemption} is fulfilled already, so nothing changed: a job run twice can take it as done, with error.is_already_fulfilled()"
    )]
    #[status(409)]
    AlreadyFulfilled { redemption: i64 },

    /// The redemption was released already and its points given back. Nothing changed.
    #[error(
        "Redemption {redemption} is released already and its points given back, so nothing changed"
    )]
    #[status(409)]
    AlreadyReleased { redemption: i64 },

    /// The coupon was used already.
    #[error(
        "The coupon {code} was used already, so nothing changed: refuse it at the till, with error.is_coupon_used()"
    )]
    #[status(409)]
    CouponUsed { code: String },

    /// No redemption has the coupon code.
    #[error(
        "No redemption has the coupon {code}: check the code as the customer gave it, in capitals with its dash"
    )]
    #[status(404)]
    UnknownCoupon { code: String },

    /// No points were earned on the account with the key a reversal names.
    #[error(
        "No points were earned on this account with the key `{key}`, so there is nothing to reverse: give the key the points were earned with, such as `order:42`"
    )]
    #[status(422)]
    NotEarned { key: String },

    /// An argument isn't one the call can take, as `message` says.
    #[error("{message}")]
    #[status(422)]
    Invalid { message: String },

    /// A setting isn't one the package can work with, as `message` says.
    #[error("{setting} {message}")]
    #[status(500)]
    Config { setting: String, message: String },

    /// Money was refused by laravel-currency, as its message says.
    #[error(transparent)]
    #[status(422)]
    #[serde(skip)]
    Money(#[from] laravel_currency::Error),
}

impl Error {
    /// The error of a setting that's wrong, as `message` says.
    pub(crate) fn config(setting: &str, message: impl Into<String>) -> Self {
        Self::Config {
            setting: setting.to_owned(),
            message: message.into(),
        }
    }

    /// The error of an argument that's wrong, as `message` says.
    pub(crate) fn invalid(message: impl Into<String>) -> Self {
        Self::Invalid {
            message: message.into(),
        }
    }

    /// What to tell the people the application serves, such as a customer through a JSON API, in
    /// plain words: no code, unlike the developer's `Display`. It's the `message` a JSON client
    /// gets.
    ///
    /// ```
    /// use laravel_rewards::Error;
    ///
    /// let short = Error::NotEnoughPoints { balance: 120, needed: 500 };
    /// assert_eq!(short.message(), "You have 120 points, and this needs 500.");
    /// assert!(short.to_string().contains("user.points()"));
    /// ```
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::NotEnoughPoints { balance, needed } => {
                format!("You have {balance} points, and this needs {needed}.")
            }
            Self::CapReached {
                resets_at: Some(at),
                timezone,
                ..
            } => format!(
                "You've earned all the points this gives until {}.",
                at.to_zoned_datetime(TimeZone::get(timezone).unwrap_or(TimeZone::UTC))
                    .format("%Y-%m-%d %H:%M %Q")
            ),
            Self::CapReached {
                resets_at: None, ..
            } => "You've earned all the points this gives.".to_owned(),
            Self::WrongCurrency {
                expected, given, ..
            } => format!("This earns points in {expected}, not {given}."),
            Self::OutOfStock { reward } => format!("{reward} is out of stock."),
            Self::RewardInactive { reward } => format!("{reward} isn't available."),
            Self::AlreadyFulfilled { .. } => "This reward was handed over already.".to_owned(),
            Self::AlreadyReleased { .. } => {
                "This redemption was cancelled already, and its points given back.".to_owned()
            }
            Self::CouponUsed { code } => format!("The coupon {code} was used already."),
            Self::UnknownCoupon { code } => format!("There's no coupon {code}."),
            Self::NotEarned { .. } => "There are no points to take back for this.".to_owned(),
            Self::Invalid { .. } => "That isn't something rewards can do.".to_owned(),
            Self::UnknownRule { .. } | Self::Config { .. } => {
                "Rewards aren't set up right yet.".to_owned()
            }
            Self::Money(error) => error.to_string(),
        }
    }

    /// The body a JSON client gets: the plain [`message`](Self::message), the
    /// [`code`](Self::code) as `error`, and the refusal's fields but a `message` of its own,
    /// which the plain message says.
    pub(crate) fn body(&self) -> Value {
        let mut body = json!({ "message": self.message(), "error": self.code() });
        if let Ok(Value::Object(tagged)) = serde_json::to_value(self)
            && let Some((_, Value::Object(fields))) = tagged.into_iter().next()
        {
            for (field, value) in fields {
                if field != "message" {
                    body[field] = value;
                }
            }
        }
        body
    }

    /// The package's error inside a `laravel::Error`, as the async calls return it.
    ///
    /// ```
    /// use laravel_rewards::Error;
    ///
    /// let error: laravel::Error = Error::CouponUsed { code: "K7Q2-M9XA".into() }.into();
    ///
    /// assert!(matches!(Error::from_laravel(&error), Some(Error::CouponUsed { .. })));
    /// ```
    #[must_use]
    pub fn from_laravel(error: &laravel::Error) -> Option<&Self> {
        error.downcast_ref::<Self>()
    }
}

/// The checks of [`RewardsError`], one per variant, each with its doc comment and example.
macro_rules! checks {
    ($($method:ident => $variant:ident,)*) => {
        /// Checks on a `laravel::Error` for each refusal, so the common case needs no `match`:
        /// `error.is_not_enough_points()`. It's in the prelude. [`Error::from_laravel`] gets the
        /// refusal back, to match on its fields.
        ///
        /// ```no_run
        /// use laravel_rewards::prelude::*;
        ///
        /// # async fn example(user: impl HasPoints) -> laravel::Result<()> {
        /// match Rewards::deduct(&user, 500).for_("raffle").await {
        ///     Err(error) if error.is_not_enough_points() => { /* not yet */ }
        ///     result => { result?; }
        /// }
        /// # Ok(()) }
        /// ```
        pub trait RewardsError {
            $(
                #[doc = concat!("Whether this is [`Error::", stringify!($variant), "`].")]
                ///
                /// ```
                /// use laravel_rewards::prelude::*;
                ///
                #[doc = concat!("fn refused(error: &laravel::Error) -> bool {\n    error.", stringify!($method), "()\n}")]
                /// ```
                fn $method(&self) -> bool;
            )*
        }

        impl Error {
            /// The refusal's name for a client, as JSON's `error` gives it: its variant in snake
            /// case, as its check has it, such as `out_of_stock` for
            /// [`is_out_of_stock`](RewardsError::is_out_of_stock).
            ///
            /// ```
            /// use laravel_rewards::Error;
            ///
            /// assert_eq!(Error::OutOfStock { reward: "Free coffee".into() }.code(), "out_of_stock");
            /// ```
            #[must_use]
            pub fn code(&self) -> &'static str {
                match self {
                    $(Self::$variant { .. } => &stringify!($method)[3..],)*
                }
            }
        }

        impl RewardsError for laravel::Error {
            $(
                fn $method(&self) -> bool {
                    matches!(self.downcast_ref(), Some(Error::$variant { .. }))
                }
            )*
        }
    };
}

checks! {
    is_not_enough_points => NotEnoughPoints,
    is_cap_reached => CapReached,
    is_unknown_rule => UnknownRule,
    is_wrong_currency => WrongCurrency,
    is_out_of_stock => OutOfStock,
    is_reward_inactive => RewardInactive,
    is_already_fulfilled => AlreadyFulfilled,
    is_already_released => AlreadyReleased,
    is_coupon_used => CouponUsed,
    is_unknown_coupon => UnknownCoupon,
    is_not_earned => NotEarned,
    is_invalid => Invalid,
    is_config => Config,
    is_money => Money,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gives_json_clients_a_code_a_plain_message_and_the_fields() {
        let short = Error::NotEnoughPoints {
            balance: 120,
            needed: 500,
        };
        assert_eq!(
            short.body(),
            json!({
                "message": "You have 120 points, and this needs 500.",
                "error": "not_enough_points",
                "balance": 120,
                "needed": 500,
            })
        );
        let invalid = Error::invalid("give a positive number").body();
        assert_eq!(invalid["error"], "invalid");
        assert_eq!(
            invalid["message"], "That isn't something rewards can do.",
            "the developer's message stays in the log"
        );

        let capped = Error::CapReached {
            rule: "review".to_owned(),
            resets_at: Some("2026-12-12T00:00:00Z".parse().unwrap()),
            timezone: "UTC".to_owned(),
        };
        assert_eq!(
            capped.body(),
            json!({
                "message": "You've earned all the points this gives until 2026-12-12 00:00 UTC.",
                "error": "cap_reached",
                "rule": "review",
                "resets_at": "2026-12-12T00:00:00Z",
                "timezone": "UTC",
            })
        );
        let local = Error::CapReached {
            rule: "coffee".to_owned(),
            resets_at: Some("2026-12-12T05:00:00Z".parse().unwrap()),
            timezone: "America/New_York".to_owned(),
        };
        assert_eq!(
            local.message(),
            "You've earned all the points this gives until 2026-12-12 00:00 America/New_York."
        );
        let once = Error::CapReached {
            rule: "signup".to_owned(),
            resets_at: None,
            timezone: "UTC".to_owned(),
        };
        assert_eq!(once.message(), "You've earned all the points this gives.");
        let euros = Error::WrongCurrency {
            rule: "purchase".to_owned(),
            expected: "USD".to_owned(),
            given: "EUR".to_owned(),
        };
        assert_eq!(euros.message(), "This earns points in USD, not EUR.");

        let money = Error::Money(laravel_currency::Error::Overflow).body();
        assert_eq!(money["error"], "money");
        assert!(money["message"].as_str().unwrap().contains("too large"));
    }
}
