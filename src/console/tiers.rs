//! `rewards:tiers`, scheduled daily.

use laravel::console::{Console, clap};
use laravel::container::Registrar;

use crate::PointsAccount;

/// Re-evaluate every account with a tier, so one that no longer earns it drops once its grace
/// ends. Safe on every server at once: each account is locked while it's evaluated.
#[derive(clap::Parser)]
#[command(name = "rewards:tiers")]
struct TiersCommand;

#[laravel::console::command]
impl TiersCommand {
    async fn handle(self, console: &mut Console) -> laravel::Result<()> {
        let accounts = PointsAccount::query().filter(PointsAccount::tier.is_not_null());
        let checked = super::each(accounts, async |account| {
            crate::tiers::evaluate(account, 0).await
        })
        .await?;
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
