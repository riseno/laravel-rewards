//! `rewards:expire`, scheduled hourly.

use laravel::console::{Console, clap};
use laravel::container::Registrar;
use laravel::db;
use laravel::stream::TryStreamExt;
use laravel::time::{Dates, ToSpan};

use crate::models::ledger::locked;
use crate::models::owner::Owner;
use crate::rules::expiry::{LOTS, sweep, warn};
use crate::{LedgerEntry, PointsAccount, RewardsConfig};

/// Write off the points that have expired, then warn of those that expire within
/// `REWARDS_EXPIRY_WARNING_DAYS`, each account locked in a transaction of its own.
#[derive(clap::Parser)]
#[command(name = "rewards:expire")]
pub(crate) struct Expire;

#[laravel::console::command]
impl Expire {
    async fn handle(self, console: &mut Console) -> laravel::Result<()> {
        let now = laravel::now().timestamp();
        // ponytail: each run adds up every entry, per account; keep a next expiry on the account
        // when the ledger outgrows an hourly scan.
        // What has expired is the points of the entries that aren't live lots...
        let expired = PointsAccount::query().filter(
            PointsAccount::id.is_in(
                db::table("rewards_entries")
                    .select(["account_id"])
                    .filter(
                        (LedgerEntry::kind.is_in(LOTS) & LedgerEntry::expires_at.le(now))
                            | !LedgerEntry::kind.is_in(LOTS),
                    )
                    .group_by(["account_id"])
                    .having(LedgerEntry::points.sum().gt(0)),
            ),
        );
        let swept = each(expired, async |account| sweep(account).await).await?;

        let days = RewardsConfig::current().expiry_warning_days;
        let mut warned = 0;
        if days > 0 {
            let until = now.plus(days.days());
            let expiring = PointsAccount::query().filter(PointsAccount::id.is_in(
                db::table("rewards_entries").select(["account_id"]).filter(
                    LedgerEntry::kind.is_in(LOTS)
                        & LedgerEntry::expires_at.gt(now)
                        & LedgerEntry::expires_at.le(until)
                        & (PointsAccount::warned_until.is_null()
                            | LedgerEntry::expires_at.gt(PointsAccount::warned_until)),
                ),
            ));
            warned = each(expiring, async |account| warn(account, until).await).await?;
        }
        console.info(format!(
            "Wrote off expired points on {}, and warned {warned} of points expiring soon.",
            super::accounts(swept)
        ));
        Ok(())
    }
}

/// Run `work` on each account `accounts` finds, locked, in a transaction of its own: how many.
async fn each(
    accounts: db::Builder<PointsAccount>,
    work: impl AsyncFnOnce(&mut PointsAccount) -> laravel::Result<()> + Clone,
) -> laravel::Result<usize> {
    let mut count = 0;
    let mut chunks = accounts.chunk_by_id(100);
    while let Some(chunk) = chunks.try_next().await? {
        for account in chunk {
            let owner = Owner {
                kind: account.owner_type,
                id: account.owner_id,
                organization: account.organization_id,
            };
            locked(&owner, work.clone()).await?;
            count += 1;
        }
    }
    Ok(count)
}

pub(crate) fn register(app: &mut Registrar) {
    app.commands().add::<Expire>();
    app.schedule().command("rewards:expire").hourly();
}
