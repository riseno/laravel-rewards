use std::future::{Future, IntoFuture};
use std::pin::Pin;

use laravel::db::Builder;
use laravel_currency::Money;

use crate::models::owner::current_organization;
use crate::{Error, Reward};

impl Reward {
    /// The current organization's catalog: its active rewards, to `.get()` or filter further.
    ///
    /// ```no_run
    /// use laravel_rewards::prelude::*;
    ///
    /// # async fn example() -> laravel::Result<()> {
    /// let catalog = Reward::catalog().get().await?;
    /// let affordable = Reward::catalog().filter(Reward::cost.le(500)).get().await?;
    /// # Ok(()) }
    /// ```
    pub fn catalog() -> Builder<Reward> {
        Reward::query()
            .filter(Reward::organization_id.eq(current_organization()) & Reward::active.eq(true))
    }

    /// Add `name` to the current organization's catalog, at `cost` points: a coupon, in
    /// unlimited stock, unless the reward says otherwise.
    ///
    /// ```no_run
    /// use laravel_rewards::prelude::*;
    ///
    /// # async fn example() -> laravel::Result<()> {
    /// let coffee = Reward::make("Free coffee", 500).stock(100).save().await?;
    /// let mug = Reward::make("Mug", 2_000).fulfilled_by("mug").inactive().await?;
    /// # Ok(()) }
    /// ```
    pub fn make(name: impl Into<String>, cost: i64) -> PendingReward {
        PendingReward {
            name: name.into(),
            cost,
            stock: None,
            fulfilment: "coupon".to_owned(),
            value: None,
            active: true,
        }
    }

    /// What it's worth, for a coupon or credit given a value.
    ///
    /// ```no_run
    /// use laravel_rewards::prelude::*;
    ///
    /// # async fn example() -> laravel::Result<()> {
    /// let ten = Money::of_minor(1_000, "USD")?;
    /// let voucher = Reward::make("$10 off", 2_500).coupon(ten).save().await?;
    /// assert_eq!(voucher.value(), Some(ten));
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn value(&self) -> Option<Money> {
        Money::of_minor(self.value_amount?, self.value_currency.as_deref()?).ok()
    }
}

/// A reward to add to the catalog: give it stock, a value or a fulfilment, then `.save()` or
/// `.await` it for the [`Reward`].
///
/// ```no_run
/// use laravel_rewards::prelude::*;
///
/// # async fn example() -> laravel::Result<()> {
/// let coffee = Reward::make("Free coffee", 500).stock(100).await?;
/// # Ok(()) }
/// ```
#[derive(Clone, Debug)]
#[must_use = "a reward isn't in the catalog until it's saved"]
pub struct PendingReward {
    name: String,
    cost: i64,
    stock: Option<i64>,
    fulfilment: String,
    value: Option<Money>,
    active: bool,
}

impl PendingReward {
    /// Offer only `stock` of it: a redemption takes one while there's one left.
    ///
    /// ```no_run
    /// # async fn example() -> laravel::Result<()> {
    /// laravel_rewards::Reward::make("Free coffee", 500).stock(100).await?;
    /// # Ok(()) }
    /// ```
    pub fn stock(mut self, stock: i64) -> Self {
        self.stock = Some(stock);
        self
    }

    /// Hand it over as a coupon worth `value`, which the application takes off at the till.
    ///
    /// ```no_run
    /// # async fn example() -> laravel::Result<()> {
    /// let ten = laravel_currency::Money::of_minor(1_000, "USD")?;
    /// laravel_rewards::Reward::make("$10 off", 2_500).coupon(ten).await?;
    /// # Ok(()) }
    /// ```
    pub fn coupon(mut self, value: Money) -> Self {
        self.value = Some(value);
        self.fulfilled_by("coupon")
    }

    /// Hand it over as store credit worth `value`, which the application's `RewardRedeemed`
    /// listener credits.
    ///
    /// ```no_run
    /// # async fn example() -> laravel::Result<()> {
    /// let five = laravel_currency::Money::of_minor(500, "USD")?;
    /// laravel_rewards::Reward::make("$5 credit", 1_000).credit(five).await?;
    /// # Ok(()) }
    /// ```
    pub fn credit(mut self, value: Money) -> Self {
        self.value = Some(value);
        self.fulfilled_by("credit")
    }

    /// Hand it over with the fulfilment the provider's `.fulfil(name, ..)` registers.
    ///
    /// ```no_run
    /// # async fn example() -> laravel::Result<()> {
    /// laravel_rewards::Reward::make("Mug", 2_000).fulfilled_by("mug").await?;
    /// # Ok(()) }
    /// ```
    pub fn fulfilled_by(mut self, name: impl Into<String>) -> Self {
        self.fulfilment = name.into();
        self
    }

    /// Keep it out of the catalog: it can't be redeemed until it's made active.
    ///
    /// ```no_run
    /// # async fn example() -> laravel::Result<()> {
    /// laravel_rewards::Reward::make("Summer tote", 1_500).inactive().await?;
    /// # Ok(()) }
    /// ```
    pub fn inactive(mut self) -> Self {
        self.active = false;
        self
    }

    /// Add it to the catalog.
    ///
    /// ```no_run
    /// # async fn example() -> laravel::Result<()> {
    /// let coffee = laravel_rewards::Reward::make("Free coffee", 500).save().await?;
    /// # Ok(()) }
    /// ```
    pub async fn save(self) -> laravel::Result<Reward> {
        if self.cost < 0 {
            return Err(Error::invalid(format!(
                "{} points can't be what {} costs: give 0 or more",
                self.cost, self.name
            ))
            .into());
        }
        if let Some(stock) = self.stock.filter(|stock| *stock < 0) {
            return Err(Error::invalid(format!(
                "{stock} can't be the stock of {}: give 0 or more, or no .stock() for unlimited",
                self.name
            ))
            .into());
        }
        Reward::create()
            .organization_id(current_organization())
            .name(self.name)
            .cost(self.cost)
            .stock(self.stock)
            .fulfilment(self.fulfilment)
            .value_amount(self.value.map(|value| value.amount))
            .value_currency(self.value.map(|value| value.currency.code().to_owned()))
            .active(self.active)
            .await
    }
}

impl IntoFuture for PendingReward {
    type Output = laravel::Result<Reward>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.save())
    }
}
