//! laravel-ticketing's paid orders earn outside any organization on what their refunds so far
//! left, keyed `ticketing_order:{order_id}`, and their later refunds take back their share, keyed
//! `ticketing_refund:{refund_id}`.

use std::sync::Arc;

use laravel::event::Event;
use laravel_currency::Money;
use laravel_ticketing::{OrderPaid, Refund, RefundIssued, RefundStatus};
use serde_json::json;

use super::{owner, settle};
use crate::models::ledger::{keyed, locked};
use crate::models::owner::Owner;
use crate::{EntryKind, Error, HasPoints, Rewards, RewardsServiceProvider};

impl RewardsServiceProvider {
    /// Earn the rule `rule` on each laravel-ticketing order's total for the `M` whose key is its
    /// `user_id`, on `OrderPaid`, and take back each refund's share of it on `RefundIssued`. The
    /// outbox delivers an event at least once, on any server, in no set order, and each earns or
    /// takes back once: an order earns on its total less the refunds it has by then that didn't
    /// fail, never below zero, and those refunds take nothing back when they're heard. An order
    /// without a user, or whose user no longer exists, earns nothing. Orders carry no
    /// organization, so the points are outside any (organization 0), whichever is current when
    /// the outbox publishes. Give `rule` a `per`, as a refund takes back the share of the spend
    /// it is.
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
                        // Under the account's lock, so a refund heard meanwhile waits and finds
                        // whether the order left it out...
                        let earned = locked(&outside(&user), async |_| {
                            let refunds = Refund::query()
                                .filter(Refund::order_id.eq(paid.order_id))
                                .get()
                                .await?;
                            // ...a failed one's money stayed with the shop, as laravel-ticketing
                            // counts it.
                            let mut kept = paid.total;
                            for refund in &refunds {
                                if refund.status != RefundStatus::Failed {
                                    kept = kept.subtract(refund.amount).map_err(Error::from)?;
                                }
                            }
                            let ids: Vec<i64> = refunds.iter().map(|refund| refund.id).collect();
                            Rewards::earn(&user, rule.as_str())
                                .organization(0)
                                .spend(Money {
                                    amount: kept.amount.max(0),
                                    ..kept
                                })
                                .metadata(json!({ "order": paid.order_id, "refunds": ids }))
                                .key(format!("ticketing_order:{}", paid.order_id))
                                .await
                        })
                        .await;
                        settle("OrderPaid", earned)
                    }
                })
                .listen(async |refund: Event<RefundIssued>| {
                    let Some(user) = owner::<M>(refund.user_id).await? else {
                        return Ok(());
                    };
                    let order = format!("ticketing_order:{}", refund.order_id);
                    let reverse = Rewards::reverse(&user, order.as_str())
                        .organization(0)
                        .refund(refund.amount)
                        .key(format!("ticketing_refund:{}", refund.refund_id));
                    // An owner without an account earned nothing, and the reversal says so
                    // without making one...
                    let owner = outside(&user);
                    if !owner.account().exists().await? {
                        return settle("RefundIssued", reverse.await);
                    }
                    let reversed = locked(&owner, async |account| {
                        let left_out = keyed(account, Some(&order), EntryKind::Earned)
                            .await?
                            .is_some_and(|earned| {
                                let ids = earned.metadata["refunds"].as_array();
                                ids.into_iter()
                                    .flatten()
                                    .any(|id| id.as_i64() == Some(refund.refund_id))
                            });
                        if left_out {
                            return Ok(None);
                        }
                        reverse.await
                    })
                    .await;
                    settle("RefundIssued", reversed)
                });
        }));
        self
    }
}

/// `user`'s points outside any organization, where orders earn.
fn outside<M: HasPoints>(user: &M) -> Owner {
    Owner {
        organization: 0,
        ..Owner::of(user)
    }
}
