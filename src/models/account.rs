use laravel::db::{self, col, values};
use laravel::model::model;
use laravel::time::Timestamp;

use crate::HasPoints;
use crate::models::ATTEMPTS;
use crate::models::owner::Owner;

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
#[model(table = "rewards_accounts")]
#[non_exhaustive]
pub struct PointsAccount {
    pub id: i64,
    /// The owning model's table, such as `users`.
    pub owner_type: String,
    pub owner_id: i64,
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
        // ponytail: the default connection's table, which is the model's unless it names another.
        db::table(M::META.table)
            .filter(col(M::META.key.name()).eq(self.owner_id))
            .first::<M>()
            .await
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
        db::transaction_with_attempts(ATTEMPTS, async |transaction| {
            if transaction.level() > 1 {
                return Ok(0);
            }
            db::table("rewards_accounts")
                .insert_or_ignore(values! {
                    owner_type: owner.kind.as_str(),
                    owner_id: owner.id,
                    organization_id: owner.organization,
                    balance: 0,
                    created_at: now,
                    updated_at: now,
                })
                .await
        })
        .await?;
        Ok(())
    }

    /// The owner's account, locked until the caller's transaction ends, made if there's none.
    pub(crate) async fn lock(owner: &Owner) -> laravel::Result<Self> {
        // A write first, which changes nothing: SQLite's one write lock from the start, where a
        // read that turns into a write fails when another server wrote between, and the row's
        // lock on PostgreSQL and MySQL. MySQL counts an unchanged row as no row, so the read
        // below says whether there's one...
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
                .owner_id(owner.id)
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
