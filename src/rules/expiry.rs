//! FIFO expiry, with no state per lot: the points left are the newest, so what has expired is the
//! balance less the points of the lots that haven't, when that's positive.

use laravel::time::Timestamp;

use crate::models::ledger::{Posting, post};
use crate::{EntryKind, LedgerEntry, PointsAccount, PointsExpired, PointsExpiringSoon};

/// The entries that are lots: each one's points expire at its `expires_at`, if it has one.
pub(crate) const LOTS: [EntryKind; 3] =
    [EntryKind::Earned, EntryKind::Reversed, EntryKind::Released];

/// Write an `Expired` entry for what has expired on the locked `account`, if anything, so its
/// balance is what it can spend. The ledger runs it under the lock before every spend.
pub(crate) async fn sweep(account: &mut PointsAccount) -> laravel::Result<()> {
    let expired = expired(account).await?;
    if expired == 0 {
        return Ok(());
    }
    let entry = post(account, Posting::new(EntryKind::Expired, -expired)).await?;
    PointsExpired {
        account: account.clone(),
        entry,
    }
    .dispatch()
    .await
}

/// What `account` can spend now, without the lock: its balance less what has expired.
pub(crate) async fn spendable(account: &PointsAccount) -> laravel::Result<i64> {
    Ok(account.balance - expired(account).await?)
}

/// Dispatch [`PointsExpiringSoon`] for each lot of the locked `account` that expires by `until`
/// and hasn't been warned of, with the points that expire then, and move `warned_until` past
/// them. Lots that expire at one time are one lot.
pub(crate) async fn warn(account: &mut PointsAccount, until: Timestamp) -> laravel::Result<()> {
    let now = laravel::now().timestamp();
    let lots = LedgerEntry::query()
        .filter(
            LedgerEntry::account_id.eq(account.id)
                & LedgerEntry::kind.is_in(LOTS)
                & LedgerEntry::expires_at.gt(now)
                & LedgerEntry::expires_at.le(until),
        )
        .oldest(LedgerEntry::expires_at)
        .get()
        .await?;
    let mut live = live(account, now).await?;
    let mut expired = (account.balance - live).max(0);
    let mut last = account.warned_until;
    for lot in lots.chunk_by(|a, b| a.expires_at == b.expires_at) {
        let Some(at) = lot[0].expires_at else {
            continue;
        };
        live -= lot.iter().map(|entry| entry.points).sum::<i64>();
        let by_then = (account.balance - live).max(0);
        let points = by_then - expired;
        expired = by_then;
        if last.is_some_and(|warned| at <= warned) {
            continue;
        }
        if points > 0 {
            PointsExpiringSoon {
                account: account.clone(),
                points,
                expires_at: at,
            }
            .dispatch()
            .await?;
        }
        last = Some(at);
    }
    if last != account.warned_until {
        PointsAccount::query()
            .filter(PointsAccount::id.eq(account.id))
            .update()
            .warned_until(last)
            .await?;
        account.warned_until = last;
    }
    Ok(())
}

/// How many of `account`'s points have expired and aren't written off yet.
async fn expired(account: &PointsAccount) -> laravel::Result<i64> {
    let live = live(account, laravel::now().timestamp()).await?;
    Ok((account.balance - live).max(0))
}

/// The points of `account`'s lots that are still live at `at`.
async fn live(account: &PointsAccount, at: Timestamp) -> laravel::Result<i64> {
    let live = LedgerEntry::query()
        .filter(
            LedgerEntry::account_id.eq(account.id)
                & LedgerEntry::kind.is_in(LOTS)
                & (LedgerEntry::expires_at.is_null() | LedgerEntry::expires_at.gt(at)),
        )
        .sum::<i64>(LedgerEntry::points)
        .await?;
    Ok(live.unwrap_or(0))
}
