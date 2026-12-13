//! Points for sibling packages' payments, taken back by their refunds.

#[cfg(feature = "invoices")]
mod invoices;
#[cfg(feature = "ticketing")]
mod ticketing;

#[cfg(any(feature = "ticketing", feature = "invoices"))]
use crate::{Error, HasPoints, LedgerEntry};

/// The `M` whose key is `id`, or `None` for no key, or one that no longer exists.
#[cfg(any(feature = "ticketing", feature = "invoices"))]
async fn owner<M: HasPoints>(id: Option<i64>) -> laravel::Result<Option<M>> {
    use laravel::db::{self, col};

    let Some(id) = id else {
        return Ok(None);
    };
    db::table(M::META.table)
        .filter(col(M::META.key.name()).eq(id))
        .first::<M>()
        .await
}

/// A listener's result from what its earn or reversal did. The package's refusals, such as a
/// reached cap or a refund of an order that earned nothing, are logged and earn nothing, as
/// hearing the event again won't change them. Other errors, such as the database's, fail the
/// listener, so laravel-ticketing's outbox delivers the event again.
#[cfg(any(feature = "ticketing", feature = "invoices"))]
fn settle(event: &str, done: laravel::Result<Option<LedgerEntry>>) -> laravel::Result<()> {
    let Err(error) = done else {
        return Ok(());
    };
    match Error::from_laravel(&error) {
        Some(refusal @ (Error::CapReached { .. } | Error::NotEarned { .. })) => {
            tracing::debug!(error = refusal.code(), "{event} moved no points: {refusal}");
        }
        Some(refusal) => {
            tracing::warn!(error = refusal.code(), "{event} moved no points: {refusal}");
        }
        None => return Err(error),
    }
    Ok(())
}
