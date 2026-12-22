use laravel::db::Transaction;

/// A family's people, a kid without an account among them: a UUID key, as the phone makes it.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    tx.schema()
        .create("people", |table| {
            table.uuid("id").primary();
            table.big_integer("organization_id");
            table.string("name");
            table.timestamps();
        })
        .await
}
