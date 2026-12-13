//! laravel-invoices' paid invoices earn, keyed `invoice:{id}`, and their credit notes take back
//! their share, keyed `credit_note:{id}`.

use std::sync::Arc;

use laravel::event::Event;
use laravel_invoices::{Invoice, InvoiceCredited, InvoiceKind, InvoicePaid};
use serde_json::json;

use super::{owner, settle};
use crate::{Error, HasPoints, Rewards, RewardsServiceProvider};

impl RewardsServiceProvider {
    /// Earn the rule `rule` on each laravel-invoices invoice made out to an `M`, on
    /// `InvoicePaid`, for what's left of its total after its credit notes, and take back each
    /// credit note's share of it on `InvoiceCredited`. Each earns or takes back once, however
    /// often it's heard. An invoice made out to anyone else, or to an `M` that no longer
    /// exists, earns nothing. An invoice made from a laravel-ticketing order earns with the
    /// order's key, and a credit note made from its refund takes back with the refund's, so
    /// with `.ticketing()` too an order earns once. Give `rule` a `per`, as a
    /// credit note takes back the share of the spend it is.
    ///
    /// ```
    /// use laravel_rewards::prelude::*;
    ///
    /// # fn example<User: HasPoints>() -> Result<(), laravel_currency::Error> {
    /// let provider = RewardsServiceProvider::new()
    ///     .rule(Rule::new("purchase").per(Money::of_minor(100, "EUR")?, 1))
    ///     .invoices::<User>("purchase");
    /// # Ok(()) }
    /// ```
    #[must_use]
    pub fn invoices<M: HasPoints>(mut self, rule: &str) -> Self {
        let rule = rule.to_owned();
        self.hooks.push(Arc::new(move |app| {
            let rule = rule.clone();
            app.events()
                .listen(move |paid: Event<InvoicePaid>| {
                    let rule = rule.clone();
                    async move {
                        let invoice = &paid.invoice;
                        // A credit note is marked paid once its money has gone back, which earns
                        // nothing...
                        if invoice.kind != InvoiceKind::Invoice {
                            return Ok(());
                        }
                        let Some(buyer) = buyer::<M>(invoice).await? else {
                            return Ok(());
                        };
                        let spend = invoice
                            .total
                            .subtract(invoice.credited)
                            .map_err(Error::from)?;
                        let earned = Rewards::earn(&buyer, rule)
                            .spend(spend)
                            .metadata(json!({ "invoice": invoice.id }))
                            .key(key(invoice))
                            .await;
                        settle("InvoicePaid", earned)
                    }
                })
                .listen(async |credited: Event<InvoiceCredited>| {
                    let Some(buyer) = buyer::<M>(&credited.invoice).await? else {
                        return Ok(());
                    };
                    let reversed = Rewards::reverse(&buyer, key(&credited.invoice))
                        .refund(credited.credit_note.total)
                        .key(key(&credited.credit_note))
                        .await;
                    settle("InvoiceCredited", reversed)
                });
        }));
        self
    }
}

/// The `M` `invoice` is made out to, or `None` for anyone else.
async fn buyer<M: HasPoints>(invoice: &Invoice) -> laravel::Result<Option<M>> {
    if invoice.buyer_type.as_deref() != Some(M::META.table) {
        return Ok(None);
    }
    owner::<M>(invoice.buyer_id).await
}

/// The key `invoice` earns with, or a credit note takes back with: the laravel-ticketing order's
/// or refund's it was made from, which the `ticketing` feature uses too.
fn key(invoice: &Invoice) -> String {
    match (invoice.source_type.as_deref(), invoice.source_id) {
        (Some("ticketing_orders"), Some(id)) => format!("ticketing_order:{id}"),
        (Some("ticketing_refunds"), Some(id)) => format!("ticketing_refund:{id}"),
        _ if invoice.kind == InvoiceKind::CreditNote => format!("credit_note:{}", invoice.id),
        _ => format!("invoice:{}", invoice.id),
    }
}
