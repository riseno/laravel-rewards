//! FIFO expiry. Step 2 (earning) fills these in; the ledger calls them already.

use crate::PointsAccount;

/// Write an `Expired` entry for what has expired on the locked `account`, if anything, so its
/// balance is what it can spend. The ledger runs it under the lock before every spend.
pub(crate) async fn sweep(account: &mut PointsAccount) -> laravel::Result<()> {
    let _ = account;
    Ok(())
}

/// What `account` can spend now, without the lock: its balance less what has expired.
pub(crate) async fn spendable(account: &PointsAccount) -> laravel::Result<i64> {
    Ok(account.balance)
}
