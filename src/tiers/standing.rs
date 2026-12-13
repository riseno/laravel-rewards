//! Which tier an account stands in. Step 3 (tiers) fills this in; the ledger calls it already.

use crate::PointsAccount;

/// Move the locked `account` to the tier its points earn, keeping a higher one through its
/// grace, and dispatch `TierChanged` when it moves. The ledger runs it after every award.
pub(crate) async fn evaluate(account: &mut PointsAccount) -> laravel::Result<()> {
    let _ = account;
    Ok(())
}
