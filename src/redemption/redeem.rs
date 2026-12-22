use std::future::{Future, IntoFuture};
use std::pin::Pin;

use laravel::db::{Builder, col, values};
use laravel::model::{Model, ModelNotFound};
use serde_json::{Value, json};

use super::Fulfilments;
use crate::models::ledger::{Posting, keyed, locked, post, spend};
use crate::models::owner::{Owner, current_organization};
use crate::{
    EntryKind, Error, Fulfilment, HasPoints, PointsAccount, Redemption, RedemptionStatus, Reward,
    RewardRedeemed, Rewards, RewardsConfig,
};

impl Rewards {
    /// Spend `reward`'s cost of `owner`'s points on it, take one of its stock, and hand it over
    /// with its fulfilment, then dispatch [`RewardRedeemed`]. It fails with
    /// [`Error::RewardInactive`], [`Error::OutOfStock`] or [`Error::NotEnoughPoints`], and
    /// changes nothing, when it can't be had; however many servers redeem the last one at once,
    /// one gets it. Another organization's reward isn't found, as a deleted one isn't.
    ///
    /// ```no_run
    /// use laravel_rewards::prelude::*;
    ///
    /// # async fn example(user: impl HasPoints, coffee: Reward) -> laravel::Result<()> {
    /// let redemption = Rewards::redeem(&user, &coffee).await?;
    /// let code = redemption.code; // Some("K7Q2-M9XA"), for a coupon
    /// # Ok(()) }
    /// ```
    pub fn redeem<M: HasPoints>(owner: &M, reward: &Reward) -> PendingRedemption {
        PendingRedemption {
            owner: Owner::of(owner),
            reward: reward.clone(),
            key: None,
        }
    }

    /// Mark `redemption`, which its fulfilment left held, handed over, and dispatch
    /// [`RewardRedeemed`]. It fails with [`Error::AlreadyFulfilled`] or
    /// [`Error::AlreadyReleased`] when it isn't held, and isn't found from another organization.
    ///
    /// ```no_run
    /// # async fn example(redemption: laravel_rewards::Redemption) -> laravel::Result<()> {
    /// let sent = laravel_rewards::Rewards::fulfil(&redemption).await?;
    /// # Ok(()) }
    /// ```
    pub async fn fulfil(redemption: &Redemption) -> laravel::Result<Redemption> {
        let account = account_of(redemption).await?;
        let fulfilled = hand_over(&account, redemption, None).await?;
        RewardRedeemed {
            reward: rewards_in(account.organization_id)
                .find_or_fail(fulfilled.reward_id)
                .await?,
            account,
            redemption: fulfilled.clone(),
        }
        .dispatch()
        .await?;
        Ok(fulfilled)
    }

    /// Give `redemption`'s points back, as a [`Released`](EntryKind::Released) entry that
    /// expires after `REWARDS_EXPIRE_AFTER_DAYS`, and its stock, when its reward can't be handed
    /// over. It fails with [`Error::AlreadyFulfilled`] or [`Error::AlreadyReleased`] when it isn't
    /// held, and isn't found from another organization.
    ///
    /// ```no_run
    /// # async fn example(redemption: laravel_rewards::Redemption) -> laravel::Result<()> {
    /// let released = laravel_rewards::Rewards::release(&redemption).await?;
    /// # Ok(()) }
    /// ```
    pub async fn release(redemption: &Redemption) -> laravel::Result<Redemption> {
        let owner = Owner::of_account(&account_of(redemption).await?);
        locked(&owner, async |account| {
            let changed = account
                .redemptions()
                .filter(
                    Redemption::id.eq(redemption.id)
                        & Redemption::status.eq(RedemptionStatus::Held),
                )
                .update()
                .status(RedemptionStatus::Released)
                .released_at(laravel::now())
                .await?;
            let released = moved_on(account, redemption, changed).await?;
            let reward = rewards_in(account.organization_id)
                .find_or_fail(released.reward_id)
                .await?;
            let mut posting = Posting::new(EntryKind::Released, released.points);
            posting.reason = Some(reward.name.clone());
            posting.metadata = details(&reward, &released);
            posting.expires_at = RewardsConfig::current().expires_at(laravel::now().timestamp());
            post(account, posting).await?;
            rewards_in(account.organization_id)
                .filter(Reward::id.eq(reward.id) & Reward::stock.is_not_null())
                .update_values(values! { stock: col("stock") + 1 })
                .await?;
            Ok(released)
        })
        .await
    }

    /// Use the coupon `code`, such as `K7Q2-M9XA`, once: it fails with [`Error::CouponUsed`]
    /// after that, however many servers use it at once, and with [`Error::UnknownCoupon`] for a
    /// code that isn't one of the current organization's.
    ///
    /// ```no_run
    /// # async fn example() -> laravel::Result<()> {
    /// let redemption = laravel_rewards::Rewards::use_coupon("K7Q2-M9XA").await?;
    /// # Ok(()) }
    /// ```
    pub async fn use_coupon(code: &str) -> laravel::Result<Redemption> {
        let unknown = || Error::UnknownCoupon {
            code: code.to_owned(),
        };
        let coupons =
            || Redemption::query().filter(Redemption::organization_id.eq(current_organization()));
        let coupon = coupons()
            .filter(Redemption::code.eq(code))
            .first()
            .await?
            .ok_or_else(unknown)?;
        let used = coupons()
            .filter(Redemption::id.eq(coupon.id) & Redemption::used_at.is_null())
            .update()
            .used_at(laravel::now())
            .await?;
        if used == 0 {
            return Err(Error::CouponUsed {
                code: code.to_owned(),
            }
            .into());
        }
        coupons().find_or_fail(coupon.id).await
    }
}

/// A redemption to make: give it a key, then `.await` it for the [`Redemption`].
///
/// ```no_run
/// use laravel_rewards::prelude::*;
///
/// # async fn example(user: impl HasPoints, coffee: Reward) -> laravel::Result<()> {
/// let redemption = Rewards::redeem(&user, &coffee).key("order:1042").await?;
/// # Ok(()) }
/// ```
#[derive(Clone, Debug)]
#[must_use = "a redemption does nothing until it's awaited"]
pub struct PendingRedemption {
    owner: Owner,
    reward: Reward,
    key: Option<String>,
}

impl PendingRedemption {
    /// Make it once only: a second call with `key` for the owner, from a double-click or another
    /// server, spends nothing and returns the first call's redemption.
    ///
    /// ```no_run
    /// # async fn example(user: impl laravel_rewards::HasPoints, coffee: laravel_rewards::Reward) -> laravel::Result<()> {
    /// laravel_rewards::Rewards::redeem(&user, &coffee).key("order:1042").await?;
    /// laravel_rewards::Rewards::redeem(&user, &coffee).key("order:1042").await?; // the same one
    /// # Ok(()) }
    /// ```
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    async fn redeem(self) -> laravel::Result<Redemption> {
        let fulfilments = laravel::resolve::<Fulfilments>().await?;
        // The redemption, and what it takes to hand it over unless a keyed call made it before...
        let (held, new) = locked(&self.owner, async |account| {
            if let Some(entry) = keyed(account, self.key.as_deref(), EntryKind::Redeemed).await? {
                let Some(id) = entry.metadata.get("redemption").and_then(Value::as_i64) else {
                    return Err(Error::invalid(format!(
                        "the key {:?} was used for points that aren't a redemption: give each redemption a key of its own",
                        entry.idempotency_key.unwrap_or_default()
                    ))
                    .into());
                };
                return Ok((account.redemptions().find_or_fail(id).await?, None));
            }
            let reward = rewards_in(account.organization_id)
                .find_or_fail(self.reward.id)
                .await?;
            if !reward.active {
                return Err(Error::RewardInactive {
                    reward: reward.name,
                }
                .into());
            }
            // A cost changed on the model, past `save`'s check, would give points...
            if reward.cost < 0 {
                return Err(Error::invalid(format!(
                    "{} points can't be what {} costs: give 0 or more",
                    reward.cost, reward.name
                ))
                .into());
            }
            let fulfils = fulfilments.named(&reward.fulfilment)?;
            if reward.stock.is_some() {
                let taken = rewards_in(account.organization_id)
                    .filter(Reward::id.eq(reward.id) & Reward::stock.gt(0_i64))
                    .update_values(values! { stock: col("stock") - 1 })
                    .await?;
                if taken == 0 {
                    return Err(Error::OutOfStock {
                        reward: reward.name,
                    }
                    .into());
                }
            }
            let held = Redemption::create()
                .account_id(account.id)
                .organization_id(account.organization_id)
                .reward_id(reward.id)
                .points(reward.cost)
                .status(RedemptionStatus::Held)
                .await?;
            let mut posting = Posting::new(EntryKind::Redeemed, -reward.cost);
            posting.reason = Some(reward.name.clone());
            posting.metadata = details(&reward, &held);
            posting.key = self.key.clone();
            spend(account, posting).await?;
            Ok((held, Some((account.clone(), reward, fulfils))))
        })
        .await?;
        let Some((account, reward, fulfils)) = new else {
            return Ok(held);
        };
        let handed = match fulfils.fulfil(&held, &reward).await {
            Ok(Fulfilment::Later) => return Ok(held),
            Ok(Fulfilment::Done) => hand_over(&account, &held, None).await,
            Ok(Fulfilment::Code(code)) => hand_over(&account, &held, Some(code)).await,
            Err(error) => Err(error),
        };
        match handed {
            Ok(redemption) => {
                RewardRedeemed {
                    account,
                    redemption: redemption.clone(),
                    reward,
                }
                .dispatch()
                .await?;
                Ok(redemption)
            }
            Err(error) => {
                Rewards::release(&held).await?;
                Err(error)
            }
        }
    }
}

impl IntoFuture for PendingRedemption {
    type Output = laravel::Result<Redemption>;
    type IntoFuture = Pin<Box<dyn Future<Output = Self::Output> + Send>>;

    fn into_future(self) -> Self::IntoFuture {
        Box::pin(self.redeem())
    }
}

/// The account `redemption` spent, as the database has it, when it's in the current
/// organization's program: another organization's redemption isn't found.
async fn account_of(redemption: &Redemption) -> laravel::Result<PointsAccount> {
    let spent = Redemption::query()
        .filter(
            Redemption::id.eq(redemption.id)
                & Redemption::organization_id.eq(current_organization()),
        )
        .select_column(Redemption::account_id);
    PointsAccount::query()
        .filter(
            PointsAccount::id.is_in(spent)
                & PointsAccount::organization_id.eq(current_organization()),
        )
        .first()
        .await?
        .ok_or_else(|| {
            ModelNotFound {
                model: Redemption::META.name,
                key: Some(redemption.id.to_string()),
            }
            .into()
        })
}

/// The rewards of organization `id`'s catalog, active or not, as a query.
fn rewards_in(id: i64) -> Builder<Reward> {
    Reward::query().filter(Reward::organization_id.eq(id))
}

/// Mark `account`'s `redemption` fulfilled, with `code`, if it's still held.
async fn hand_over(
    account: &PointsAccount,
    redemption: &Redemption,
    code: Option<String>,
) -> laravel::Result<Redemption> {
    let changed = account
        .redemptions()
        .filter(Redemption::id.eq(redemption.id) & Redemption::status.eq(RedemptionStatus::Held))
        .update()
        .status(RedemptionStatus::Fulfilled)
        .code(code)
        .fulfilled_at(laravel::now())
        .await?;
    moved_on(account, redemption, changed).await
}

/// `account`'s `redemption` as it is now that `changed` rows moved it on from held, or the error
/// that says where another call moved it first.
async fn moved_on(
    account: &PointsAccount,
    redemption: &Redemption,
    changed: u64,
) -> laravel::Result<Redemption> {
    let now = account.redemptions().find_or_fail(redemption.id).await?;
    match (changed, now.status) {
        (0, RedemptionStatus::Fulfilled) => {
            Err(Error::AlreadyFulfilled { redemption: now.id }.into())
        }
        (0, _) => Err(Error::AlreadyReleased { redemption: now.id }.into()),
        _ => Ok(now),
    }
}

/// The ledger entry's metadata: which reward and which redemption, for a keyed call to find.
fn details(reward: &Reward, redemption: &Redemption) -> Value {
    json!({ "reward": reward.id, "redemption": redemption.id })
}
