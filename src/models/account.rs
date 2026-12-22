use laravel::db::{self, col, values};
use laravel::model::model;
use laravel::time::Timestamp;
use serde_json::Value;

use crate::models::ATTEMPTS;
use crate::models::owner::Owner;
use crate::{HasPoints, LedgerEntry, Redemption};

/// One owner's points in one program: the cached balance, which moves in the same transaction
/// as the ledger entry that moves it, and the tier. Made the first time the owner earns.
///
/// ```no_run
/// # async fn example(user: impl laravel_rewards::HasPoints) -> laravel::Result<()> {
/// use laravel_rewards::HasPoints;
///
/// let account = user.points_account().await?;
/// let balance = account.map_or(0, |account| account.balance);
/// # Ok(()) }
/// ```
#[cfg_attr(
    feature = "organization",
    laravel_organization::belongs_to_organization
)]
#[model(table = "rewards_accounts")]
#[non_exhaustive]
pub struct PointsAccount {
    pub id: i64,
    /// The owning model's table, such as `users`.
    pub owner_type: String,
    /// The owning model's key, as text: `42`, or a UUID.
    pub owner_id: String,
    /// The organization whose program it's in, `0` outside one.
    #[default]
    pub organization_id: i64,
    /// Every entry's points added up. It's negative only after a refund takes back points
    /// that were spent. What can be spent now is [`HasPoints::points`], less what has expired.
    #[default]
    pub balance: i64,
    /// The tier's name, or `None` below the lowest.
    pub tier: Option<String>,
    /// When it reached its tier.
    pub tier_since: Option<Timestamp>,
    /// Until when it keeps a tier it no longer qualifies for.
    pub tier_grace_until: Option<Timestamp>,
    /// Until when points that expire are warned of already.
    pub warned_until: Option<Timestamp>,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}

impl PointsAccount {
    /// The model that owns it, when it's an `M`: `None` for another model's account, or one whose
    /// model was deleted.
    ///
    /// ```no_run
    /// # #[derive(Clone)] struct User;
    /// # async fn example<User: laravel_rewards::HasPoints>(account: laravel_rewards::PointsAccount) -> laravel::Result<()> {
    /// let user: Option<User> = account.owner::<User>().await?;
    /// # Ok(()) }
    /// ```
    pub async fn owner<M: HasPoints>(&self) -> laravel::Result<Option<M>> {
        if self.owner_type != M::META.table {
            return Ok(None);
        }
        // An integer key reads as JSON, a UUID or a string as a JSON string...
        let key = serde_json::from_str::<M::Key>(&self.owner_id)
            .or_else(|_| serde_json::from_value(Value::String(self.owner_id.clone())));
        let Ok(key) = key else {
            return Ok(None);
        };
        // ponytail: the default connection's table, which is the model's unless it names another.
        let owner = db::table(M::META.table)
            .filter(M::META.key.eq(key))
            .first::<M>();
        // By the key this account holds, which laravel-organization's guard would refuse for a
        // scoped owner, such as a family's person: row-level security still holds it to the
        // current organization...
        #[cfg(feature = "organization")]
        let owner = laravel_organization::without_organization_scope(owner);
        owner.await
    }

    /// This account's row, as a query, for an update of its columns.
    pub(crate) fn row(&self) -> db::Builder<Self> {
        Self::query().filter(Self::id.eq(self.id) & Self::organization_id.eq(self.organization_id))
    }

    /// Its ledger entries, as a query.
    pub(crate) fn entries(&self) -> db::Builder<LedgerEntry> {
        LedgerEntry::query().filter(
            LedgerEntry::account_id.eq(self.id)
                & LedgerEntry::organization_id.eq(self.organization_id),
        )
    }

    /// Its redemptions, as a query.
    pub(crate) fn redemptions(&self) -> db::Builder<Redemption> {
        Redemption::query().filter(
            Redemption::account_id.eq(self.id)
                & Redemption::organization_id.eq(self.organization_id),
        )
    }

    /// Make the owner's account if there's none, before the transaction that locks it starts, so
    /// servers that award a new owner's first points at once take turns on its lock, where each
    /// inserting it would deadlock on MySQL. It commits at once; inside a transaction of the
    /// application's, which may roll it back, it makes nothing, and [`lock`](Self::lock) makes it.
    pub(crate) async fn prepare(owner: &Owner) -> laravel::Result<()> {
        if owner.account().exists().await? {
            return Ok(());
        }
        let now = laravel::now().timestamp();
        let insert = db::transaction_with_attempts(ATTEMPTS, async |transaction| {
            if transaction.level() > 1 {
                return Ok(0);
            }
            db::table("rewards_accounts")
                .insert_or_ignore(values! {
                    owner_type: owner.kind.as_str(),
                    owner_id: owner.id.as_str(),
                    organization_id: owner.organization,
                    balance: 0,
                    created_at: now,
                    updated_at: now,
                })
                .await
        });
        // laravel-organization's guard refuses an `insert or ignore` of a scoped table, as it
        // can't tell whose row it skips: this one names its organization, and skips only the
        // owner's own row...
        #[cfg(feature = "organization")]
        let insert = laravel_organization::without_organization_scope(insert);
        insert.await?;
        Ok(())
    }

    /// The owner's account, locked until the caller's transaction ends, made if there's none.
    pub(crate) async fn lock(owner: &Owner) -> laravel::Result<Self> {
        // A write first, which changes nothing: the row's lock on PostgreSQL and MySQL (SQLite
        // already holds its one write lock, as its transactions begin immediately). MySQL counts
        // an unchanged row as no row, so the read below says whether there's one...
        owner
            .account()
            .update_values(values! { balance: col("balance") })
            .await?;
        if let Some(account) = owner.account().lock_for_update().first().await? {
            return Ok(account);
        }
        // The first of its owner, inside a transaction of the application's, unless another
        // server's insert got there first, when this one waits for that one's lock...
        let made = db::transaction(async |_| {
            Self::create()
                .owner_type(owner.kind.as_str())
                .owner_id(owner.id.as_str())
                .organization_id(owner.organization)
                .await
        })
        .await;
        match made {
            Ok(account) => Ok(account),
            Err(error) if db::is_unique_violation(&error) => owner
                .account()
                .lock_for_update()
                .first()
                .await?
                .ok_or_else(|| {
                    laravel::Error::msg("the points account another server made is gone")
                }),
            Err(error) => Err(error),
        }
    }
}
