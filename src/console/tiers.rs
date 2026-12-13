//! `rewards:tiers`, scheduled daily.

use laravel::console::{Console, clap};
use laravel::container::Registrar;
use laravel::stream::TryStreamExt;

use crate::PointsAccount;
use crate::models::ledger::locked;
use crate::models::owner::Owner;

/// Re-evaluate every account with a tier, so one that no longer earns it drops once its grace
/// ends. Safe on every server at once: each account is locked while it's evaluated.
#[derive(clap::Parser)]
#[command(name = "rewards:tiers")]
struct TiersCommand;

#[laravel::console::command]
impl TiersCommand {
    async fn handle(self, console: &mut Console) -> laravel::Result<()> {
        let mut accounts = PointsAccount::query()
            .filter(PointsAccount::tier.is_not_null())
            .lazy_by_id(500);
        let mut checked = 0;
        while let Some(account) = accounts.try_next().await? {
            let owner = Owner {
                kind: account.owner_type,
                id: account.owner_id,
                organization: account.organization_id,
            };
            locked(&owner, async |account| {
                crate::tiers::evaluate(account, 0).await
            })
            .await?;
            checked += 1;
        }
        console.success(format!(
            "Checked the tiers of {}.",
            super::accounts(checked)
        ));
        Ok(())
    }
}

pub(crate) fn register(app: &mut Registrar) {
    app.commands().add::<TiersCommand>();
    app.schedule().command("rewards:tiers").daily();
}
