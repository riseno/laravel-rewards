//! The two mails `.notify::<M>()` sends: points about to expire, and a new tier.

use std::sync::Arc;

use laravel::container::Registrar;
use laravel::event::Event;
use laravel::mail::{self, Mailable};
use laravel::notification::ReceivesMail;

use crate::{HasPoints, PointsAccount, PointsExpiringSoon, RewardsServiceProvider, TierChanged};

/// The mail [`PointsExpiringSoon`] sends, with the `rewards::mail.points-expiring` view.
/// Override the view at `resources/views/vendor/rewards/mail/points-expiring.html`.
///
/// ```no_run
/// use laravel::mail;
/// use laravel_rewards::PointsExpiringMail;
///
/// # fn example() -> laravel::Result<()> {
/// let email = mail::render(PointsExpiringMail {
///     points: 40,
///     expires_on: "January 1, 2027".into(),
/// })?;
/// assert_eq!(email.subject(), "40 of your points expire on January 1, 2027");
/// # Ok(()) }
/// ```
#[derive(Clone, Debug, Mailable)]
#[mail(
    subject = "{points} of your points expire on {expires_on}",
    view = "rewards::mail.points-expiring"
)]
pub struct PointsExpiringMail {
    /// How many expire.
    pub points: i64,
    /// When the first of them expire, as `January 1, 2027`.
    pub expires_on: String,
}

/// The mail [`TierChanged`] sends, with the `rewards::mail.tier-changed` view. Override the view
/// at `resources/views/vendor/rewards/mail/tier-changed.html`.
///
/// ```no_run
/// use laravel::mail;
/// use laravel_rewards::TierChangedMail;
///
/// # async fn example(user: impl laravel_rewards::HasPoints) -> laravel::Result<()> {
/// let fake = mail::fake();
/// laravel_rewards::Rewards::award(&user, 1_000).await?;
/// fake.assert_queued_where::<TierChangedMail>(|queued| {
///     queued.mailable().to.as_deref() == Some("silver")
/// });
/// # Ok(()) }
/// ```
#[derive(Clone, Debug, Mailable)]
#[mail(
    subject = "Your rewards tier has changed",
    view = "rewards::mail.tier-changed"
)]
pub struct TierChangedMail {
    /// The tier it was, `None` below the lowest.
    pub from: Option<String>,
    /// The tier it is now, `None` below the lowest.
    pub to: Option<String>,
}

impl RewardsServiceProvider {
    /// Mail `M`, the model that collects points, at its [`ReceivesMail`] address: a
    /// [`PointsExpiringMail`] for each [`PointsExpiringSoon`], and a [`TierChangedMail`] for
    /// each [`TierChanged`]. The mail is queued, once the change it tells of commits.
    ///
    /// ```no_run
    /// use laravel::mail::Address;
    /// use laravel::model::model;
    /// use laravel::notification::ReceivesMail;
    /// use laravel_rewards::prelude::*;
    ///
    /// #[model]
    /// pub struct User {
    ///     pub id: u64,
    ///     pub email: String,
    /// }
    ///
    /// impl HasPoints for User {}
    ///
    /// impl ReceivesMail for User {
    ///     fn mail_address(&self) -> Option<Address> {
    ///         Some(Address::new(&self.email))
    ///     }
    /// }
    ///
    /// let provider = RewardsServiceProvider::new().notify::<User>();
    /// ```
    #[must_use]
    pub fn notify<M: HasPoints + ReceivesMail>(mut self) -> Self {
        self.hooks.push(Arc::new(|app: &mut Registrar| {
            app.views()
                .namespace("rewards", laravel::embed!("resources/views"));
            app.events()
                .listen(async |event: Event<PointsExpiringSoon>| {
                    let expiring = PointsExpiringMail {
                        points: event.points,
                        expires_on: event.expires_at.strftime("%B %-d, %Y").to_string(),
                    };
                    send::<M>(&event.account, expiring).await;
                })
                .listen(async |event: Event<TierChanged>| {
                    let changed = TierChangedMail {
                        from: event.from.clone(),
                        to: event.to.clone(),
                    };
                    send::<M>(&event.account, changed).await;
                });
        }));
        self
    }
}

/// Queue `mailable` to the owner of `account` when it's an `M` with an address. A failure is
/// reported rather than returned: the points are committed already, so an error would fail an
/// award that a retry would give twice, or stop `rewards:expire` before the accounts after it.
async fn send<M: HasPoints + ReceivesMail>(account: &PointsAccount, mailable: impl Mailable) {
    let queued = async {
        match account
            .owner::<M>()
            .await?
            .and_then(|owner| owner.mail_address())
        {
            Some(address) => mail::to(address).queue(mailable).await,
            None => Ok(()),
        }
    };
    if let Err(error) = queued.await {
        laravel::report(error);
    }
}
