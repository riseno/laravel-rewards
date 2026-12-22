//! The scheduled commands: `rewards:expire` hourly and `rewards:tiers` daily.

mod expire;
mod tiers;

use laravel::container::Registrar;
use laravel::db;

use crate::PointsAccount;
use crate::models::ledger::locked;
use crate::models::owner::{Owner, across, within};

/// Register the commands and their schedules.
pub(crate) fn register(app: &mut Registrar) {
    expire::register(app);
    tiers::register(app);
}

/// Run `work` on each account `accounts` finds, in every organization, locked, in a transaction
/// of its own and in the account's organization: how many.
async fn each(
    accounts: db::Builder<PointsAccount>,
    work: impl AsyncFnOnce(&mut PointsAccount) -> laravel::Result<()> + Clone,
) -> laravel::Result<usize> {
    let mut count = 0;
    let mut after = 0;
    loop {
        // A chunk read across organizations, then each account's work in its own, so row-level
        // security lets it through and its listeners hear it there...
        let chunk = across(|| {
            accounts
                .clone()
                .filter(PointsAccount::id.gt(after))
                .oldest(PointsAccount::id)
                .limit(100)
                .get()
        })
        .await?;
        let Some(last) = chunk.last() else {
            return Ok(count);
        };
        after = last.id;
        for account in chunk {
            let owner = Owner::of_account(&account);
            let work = work.clone();
            if within(account.organization_id, || locked(&owner, work))
                .await?
                .is_some()
            {
                count += 1;
            }
        }
    }
}

/// `n` accounts, or `1 account`.
fn accounts(n: usize) -> String {
    format!("{n} account{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    #[test]
    fn one_account_is_singular() {
        assert_eq!(super::accounts(1), "1 account");
        assert_eq!(super::accounts(0), "0 accounts");
        assert_eq!(super::accounts(12), "12 accounts");
    }
}
