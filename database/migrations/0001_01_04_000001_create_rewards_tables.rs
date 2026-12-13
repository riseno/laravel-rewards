use laravel::db::Transaction;

pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    // One account per owner and program. `organization_id` is 0 outside an organization, so the
    // unique index covers it: a NULL would let two accounts in.
    tx.schema()
        .create("rewards_accounts", |table| {
            table.id();
            table.string("owner_type");
            table.big_integer("owner_id");
            table.big_integer("organization_id").default(0);
            table.big_integer("balance").default(0);
            table.string("tier").nullable();
            table.timestamp("tier_since").nullable();
            table.timestamp("tier_grace_until").nullable();
            table.timestamp("warned_until").nullable();
            table.timestamps();
            table.unique(["owner_type", "owner_id", "organization_id"]);
        })
        .await?;
    // Append-only: an entry is never updated or deleted, and `balance` is the account's balance
    // after it.
    tx.schema()
        .create("rewards_entries", |table| {
            table.id();
            table.foreign_id("account_id").references("rewards_accounts");
            table.string("kind").length(16);
            table.big_integer("points");
            table.big_integer("balance");
            table.string("reason").nullable();
            table.json("metadata");
            table.string("idempotency_key").nullable();
            table.timestamp("expires_at").nullable().index();
            table.big_integer("reverses").nullable();
            table.big_integer("spend_amount").nullable();
            table.string("spend_currency").length(8).nullable();
            table.timestamp("created_at");
            table.unique(["account_id", "idempotency_key"]);
            table.index(["account_id", "kind"]);
        })
        .await?;
    tx.schema()
        .create("rewards_rewards", |table| {
            table.id();
            table.big_integer("organization_id").default(0);
            table.string("name");
            table.big_integer("cost");
            table.big_integer("stock").nullable();
            table.string("fulfilment").default("coupon");
            table.big_integer("value_amount").nullable();
            table.string("value_currency").length(8).nullable();
            table.boolean("active").default(true);
            table.timestamps();
        })
        .await?;
    tx.schema()
        .create("rewards_redemptions", |table| {
            table.id();
            table.foreign_id("account_id").references("rewards_accounts");
            table.foreign_id("reward_id").references("rewards_rewards");
            table.big_integer("points");
            table.string("status").length(16);
            table.string("code").nullable().unique();
            table.timestamp("fulfilled_at").nullable();
            table.timestamp("released_at").nullable();
            table.timestamp("used_at").nullable();
            table.timestamps();
        })
        .await
}
