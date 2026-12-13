use std::collections::BTreeMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use crate::{Error, Redemption, Reward, RewardsServiceProvider};

/// How a reward is handed over, once its points are held: the provider's `.fulfil(name, ..)`
/// names it, and a reward made with `.fulfilled_by(name)` uses it. An error gives the points and
/// the stock back.
///
/// ```no_run
/// use laravel_rewards::prelude::*;
/// use laravel_rewards::{Fulfilment, Fulfils};
///
/// struct Mug;
///
/// impl Fulfils for Mug {
///     async fn fulfil(&self, redemption: &Redemption, reward: &Reward) -> laravel::Result<Fulfilment> {
///         // Queue the parcel, and call `Rewards::fulfil(&redemption)` once it's sent...
///         Ok(Fulfilment::Later)
///     }
/// }
///
/// let provider = RewardsServiceProvider::new().fulfil("mug", Mug);
/// ```
pub trait Fulfils: Send + Sync + 'static {
    /// Hand `redemption` of `reward` over.
    ///
    /// ```no_run
    /// # use laravel_rewards::{Fulfilment, Fulfils, Redemption, Reward};
    /// # async fn example(redemption: Redemption, reward: Reward) -> laravel::Result<()> {
    /// let code = laravel_rewards::Coupon.fulfil(&redemption, &reward).await?;
    /// # Ok(()) }
    /// ```
    fn fulfil(
        &self,
        redemption: &Redemption,
        reward: &Reward,
    ) -> impl Future<Output = laravel::Result<Fulfilment>> + Send;
}

/// What a [`Fulfils`] did with a redemption.
///
/// ```
/// use laravel_rewards::Fulfilment;
///
/// let sent = Fulfilment::Code("GIFT-2026".into());
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Fulfilment {
    /// Handed over: the redemption is fulfilled.
    Done,
    /// Handed over as a code to use, such as a gift card's: the redemption is fulfilled with it.
    Code(String),
    /// To be handed over later, such as a parcel: the redemption stays held until
    /// `Rewards::fulfil(&redemption)`. `Rewards::redeem` returns it as it was before the
    /// fulfilment ran, held, even if a job on the sync queue fulfilled it since.
    Later,
}

/// The fulfilment `coupon`, a reward's unless it names another: a unique code such as
/// `K7Q2-M9XA`, which `Rewards::use_coupon` uses once.
///
/// ```no_run
/// use laravel_rewards::prelude::*;
///
/// # async fn example() -> laravel::Result<()> {
/// let coffee = Reward::make("Free coffee", 500).save().await?;
/// assert_eq!(coffee.fulfilment, "coupon");
/// # Ok(()) }
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Coupon;

impl Fulfils for Coupon {
    async fn fulfil(&self, _: &Redemption, _: &Reward) -> laravel::Result<Fulfilment> {
        Ok(Fulfilment::Code(coupon_code()))
    }
}

/// Eight characters with no `0`, `O`, `1` or `I` to misread, as `K7Q2-M9XA`.
// ponytail: about 2^40 codes, and the unique index refuses a repeat, which releases the
// redemption; retry a new code if a catalog ever hands out millions.
fn coupon_code() -> String {
    let mut code = String::new();
    while code.len() < 8 {
        code.extend(
            laravel::str::random(16)
                .to_uppercase()
                .chars()
                .filter(|c| !"0O1I".contains(*c))
                .take(8 - code.len()),
        );
    }
    code.insert(4, '-');
    code
}

/// The fulfilment `credit`: done at once, for the application's `RewardRedeemed` listener to
/// credit the reward's `value()`.
///
/// ```no_run
/// use laravel_rewards::prelude::*;
///
/// # async fn example() -> laravel::Result<()> {
/// let five = Reward::make("$5 credit", 1_000).credit(Money::of_minor(500, "USD")?).save().await?;
/// assert_eq!(five.fulfilment, "credit");
/// # Ok(()) }
/// ```
#[derive(Clone, Copy, Debug)]
pub struct Credit;

impl Fulfils for Credit {
    async fn fulfil(&self, _: &Redemption, _: &Reward) -> laravel::Result<Fulfilment> {
        Ok(Fulfilment::Done)
    }
}

type Fulfilling<'a> = Pin<Box<dyn Future<Output = laravel::Result<Fulfilment>> + Send + 'a>>;

/// [`Fulfils`] as a trait object.
pub(super) trait DynFulfils: Send + Sync {
    fn fulfil<'a>(&'a self, redemption: &'a Redemption, reward: &'a Reward) -> Fulfilling<'a>;
}

impl<F: Fulfils> DynFulfils for F {
    fn fulfil<'a>(&'a self, redemption: &'a Redemption, reward: &'a Reward) -> Fulfilling<'a> {
        Box::pin(Fulfils::fulfil(self, redemption, reward))
    }
}

/// The application's fulfilments by name, as the provider was given them: a container instance.
#[derive(Clone, Default)]
pub(crate) struct Fulfilments(BTreeMap<String, Arc<dyn DynFulfils>>);

impl Fulfilments {
    /// The fulfilment named `name`: the application's, or the built-in `coupon` or `credit`.
    pub(super) fn named(&self, name: &str) -> Result<Arc<dyn DynFulfils>, Error> {
        if let Some(fulfils) = self.0.get(name) {
            return Ok(fulfils.clone());
        }
        match name {
            "coupon" => Ok(Arc::new(Coupon)),
            "credit" => Ok(Arc::new(Credit)),
            _ => Err(Error::config(
                &format!("Reward::fulfilled_by({name:?})"),
                format!(
                    "names a fulfilment the application doesn't have: register it with RewardsServiceProvider::new().fulfil({name:?}, ..)"
                ),
            )),
        }
    }
}

impl RewardsServiceProvider {
    /// Hand the rewards made with `.fulfilled_by(name)` over with `fulfils`, or replace the
    /// fulfilment of that name, the built-in `coupon` and `credit` too.
    ///
    /// ```no_run
    /// use laravel_rewards::prelude::*;
    /// use laravel_rewards::{Fulfilment, Fulfils};
    ///
    /// struct Mug;
    ///
    /// impl Fulfils for Mug {
    ///     async fn fulfil(&self, _: &Redemption, _: &Reward) -> laravel::Result<Fulfilment> {
    ///         Ok(Fulfilment::Later)
    ///     }
    /// }
    ///
    /// let provider = RewardsServiceProvider::new().fulfil("mug", Mug);
    /// ```
    #[must_use]
    pub fn fulfil(mut self, name: &str, fulfils: impl Fulfils) -> Self {
        self.fulfilments
            .0
            .insert(name.to_owned(), Arc::new(fulfils));
        self
    }
}
