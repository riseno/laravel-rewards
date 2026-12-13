//! laravel-ticketing's paid orders earn, keyed `ticketing_order:{order_id}`, and their refunds
//! take back their share, keyed `ticketing_refund:{refund_id}`.

use std::sync::Arc;

use laravel::event::Event;
use laravel_ticketing::{OrderPaid, RefundIssued};
use serde_json::json;

use super::{owner, settle};
use crate::{HasPoints, Rewards, RewardsServiceProvider};

impl RewardsServiceProvider {
    /// Earn the rule `rule` on each laravel-ticketing order's total for the `M` whose key is its
    /// `user_id`, on `OrderPaid`, and take back each refund's share of it on `RefundIssued`. The
    /// outbox delivers an event at least once, on any server, and each earns or takes back
    /// once. An order without a user, or whose user no longer exists, earns nothing. Give `rule`
    /// a `per`, as a refund takes back the share of the spend it is.
    ///
    /// ```
    /// use laravel_rewards::prelude::*;
    ///
    /// # fn example<User: HasPoints>() -> Result<(), laravel_currency::Error> {
    /// let provider = RewardsServiceProvider::new()
    ///     .rule(Rule::new("purchase").per(Money::of_minor(100, "USD")?, 1))
    ///     .ticketing::<User>("purchase");
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn ticketing<M: HasPoints>(mut self, rule: &str) -> Self {
        let rule = rule.to_owned();
        self.hooks.push(Arc::new(move |app| {
            let rule = rule.clone();
            app.events()
                .listen(move |paid: Event<OrderPaid>| {
                    let rule = rule.clone();
                    async move {
                        let Some(user) = owner::<M>(paid.user_id).await? else {
                            return Ok(());
                        };
                        let earned = Rewards::earn(&user, rule)
                            .spend(paid.total)
                            .metadata(json!({ "order": paid.order_id }))
                            .key(format!("ticketing_order:{}", paid.order_id))
                            .await;
                        settle("OrderPaid", earned)
                    }
                })
                .listen(async |refund: Event<RefundIssued>| {
                    let Some(user) = owner::<M>(refund.user_id).await? else {
                        return Ok(());
                    };
                    let reversed =
                        Rewards::reverse(&user, format!("ticketing_order:{}", refund.order_id))
                            .refund(refund.amount)
                            .key(format!("ticketing_refund:{}", refund.refund_id))
                            .await;
                    settle("RefundIssued", reversed)
                });
        }));
        self
    }
}
