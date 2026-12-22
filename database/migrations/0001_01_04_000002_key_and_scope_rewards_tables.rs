use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    let migrate = async {
        // Any model's key, as text: `42`, or a UUID. The unique index on the owner stays.
        tx.schema()
            .alter("rewards_accounts", |table| {
                table.string("owner_id").change();
            })
            .await?;
        // Each entry and redemption carries its account's organization, so laravel-organization's
        // guard, row-level security, export and purge reach them as they do the accounts.
        for name in ["rewards_entries", "rewards_redemptions"] {
            tx.schema()
                .alter(name, |table| {
                    table.big_integer("organization_id").default(0);
                })
                .await?;
        }
        tx.query("update rewards_entries set organization_id = (select organization_id from rewards_accounts where rewards_accounts.id = rewards_entries.account_id)")
            .statement()
            .await?;
        tx.query("update rewards_redemptions set organization_id = (select organization_id from rewards_accounts where rewards_accounts.id = rewards_redemptions.account_id)")
            .statement()
            .await
    };
    // Every organization's rows, as the backfill and SQLite's copy of the changed table read and
    // write them, which the guard would refuse.
    #[cfg(feature = "organization")]
    let migrate = laravel_organization::without_organization_scope(migrate);
    migrate.await?;
    Ok(())
}
