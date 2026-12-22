//! laravel-invoices' paid invoices earn in their organization, keyed `invoice:{id}`, and their
//! credit notes take back their share, keyed `credit_note:{id}`.

use std::sync::Arc;

use laravel::event::Event;
use laravel_invoices::{Invoice, InvoiceCredited, InvoiceKind, InvoicePaid};
use serde_json::json;

use super::{owner, settle};
use crate::models::owner::across;
use crate::{Error, HasPoints, Rewards, RewardsServiceProvider};

impl RewardsServiceProvider {
    /// Earn the rule `rule` on each laravel-invoices invoice made out to an `M`, on
    /// `InvoicePaid`, for what's left of its total after its credit notes, and take back each
    /// credit note's share of it on `InvoiceCredited`. Each earns or takes back once, however
    /// often it's heard. With the `organization` feature, the points are in the program of the
    /// invoice's `organization_id`, whichever is current, or outside any organization for an
    /// invoice without one. An invoice made out to anyone else, or to an `M` that no longer
    /// exists, earns nothing, and so does one laravel-ticketing made from an order, with its
    /// credit notes, as [`ticketing`](Self::ticketing) earns the order. Give `rule` a `per`, as
    /// a credit note takes back the share of the spend it is.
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
                    // In the invoice's organization, whichever is current...
                    across(move || async move {
                        let invoice = &paid.invoice;
                        // A credit note is marked paid once its money has gone back, which earns
                        // nothing...
                        if invoice.kind != InvoiceKind::Invoice || ticketing(invoice) {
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
                            .organization(organization(invoice))
                            .spend(spend)
                            .metadata(json!({ "invoice": invoice.id }))
                            .key(key(invoice))
                            .await;
                        settle("InvoicePaid", earned)
                    })
                })
                .listen(|credited: Event<InvoiceCredited>| {
                    across(move || async move {
                        if ticketing(&credited.invoice) {
                            return Ok(());
                        }
                        let Some(buyer) = buyer::<M>(&credited.invoice).await? else {
                            return Ok(());
                        };
                        let reversed = Rewards::reverse(&buyer, key(&credited.invoice))
                            .organization(organization(&credited.invoice))
                            .refund(credited.credit_note.total)
                            .key(key(&credited.credit_note))
                            .await;
                        settle("InvoiceCredited", reversed)
                    })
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

/// Whether laravel-ticketing made `invoice` from an order, or a refund of one.
fn ticketing(invoice: &Invoice) -> bool {
    matches!(
        invoice.source_type.as_deref(),
        Some("ticketing_orders" | "ticketing_refunds")
    )
}

/// The organization whose program `invoice` earns in: its own, or none without the
/// `organization` feature, as nothing would read the points there.
fn organization(invoice: &Invoice) -> i64 {
    if cfg!(feature = "organization") {
        invoice.organization_id.unwrap_or(0)
    } else {
        0
    }
}

/// The key `invoice` earns with, or a credit note takes back with.
fn key(invoice: &Invoice) -> String {
    match invoice.kind {
        InvoiceKind::CreditNote => format!("credit_note:{}", invoice.id),
        _ => format!("invoice:{}", invoice.id),
    }
}
