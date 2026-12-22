use laravel::db::{Driver, Transaction};
use laravel_organization::rls;

/// Row-level security on the family's tables, the rewards' four with them, and the role the
/// application connects as, which it holds: not a superuser, and without BYPASSRLS.
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    for table in [
        "people",
        "rewards_accounts",
        "rewards_entries",
        "rewards_rewards",
        "rewards_redemptions",
    ] {
        rls::enable(tx, table).await?;
    }
    if tx.driver() != Driver::Postgres {
        return Ok(());
    }
    // Roles are the server's, and the tests' databases make it at once...
    tx.query(
        "DO $$ BEGIN
            IF NOT EXISTS (SELECT FROM pg_roles WHERE rolname = 'rewards_app') THEN
                CREATE ROLE rewards_app LOGIN PASSWORD 'password' NOSUPERUSER NOBYPASSRLS;
            END IF;
        EXCEPTION WHEN duplicate_object OR unique_violation THEN
            PERFORM FROM pg_roles WHERE rolname = 'rewards_app';
        END $$",
    )
    .statement()
    .await?;
    for grant in [
        "GRANT USAGE ON SCHEMA public TO rewards_app",
        "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public TO rewards_app",
        "GRANT USAGE, SELECT ON ALL SEQUENCES IN SCHEMA public TO rewards_app",
    ] {
        tx.query(grant).statement().await?;
    }
    Ok(())
}
