//! Assertions for the application's tests. Each reads the test's database, so they hold across
//! `laravel::event::fake()`, which keeps listeners from running but still writes the ledger.
//!
//! ```no_run
//! use laravel_rewards::prelude::*;
//! use laravel_rewards::testing::{assert_awarded_for, assert_balance};
//!
//! # async fn example(user: impl HasPoints) -> laravel::Result<()> {
//! let events = laravel::event::fake();
//! Rewards::award(&user, 50).for_("signup").await?;
//! assert_awarded_for(&user, "signup").await;
//! assert_balance(&user, 50).await;
//! # Ok(()) }
//! ```

use crate::{EntryKind, HasPoints, LedgerEntry, Redemption, RedemptionStatus, Reward};

/// Assert `owner` was awarded `points` in one go: an [`Earned`](EntryKind::Earned) entry of
/// that many points, from [`Rewards::award`](crate::Rewards::award) or a rule.
///
/// ```no_run
/// # async fn example(user: impl laravel_rewards::HasPoints) -> laravel::Result<()> {
/// laravel_rewards::Rewards::award(&user, 50).await?;
/// laravel_rewards::testing::assert_awarded(&user, 50).await;
/// # Ok(()) }
/// ```
pub async fn assert_awarded<M: HasPoints>(owner: &M, points: i64) {
    let earned = earned(owner).await;
    assert!(
        earned.iter().any(|entry| entry.points == points),
        "expected an award of {points} points, but the awards were {:?}",
        awards(&earned)
    );
}

/// Assert `owner` was awarded points `for_(reason)`, or by the rule named `reason`.
///
/// ```no_run
/// # async fn example(user: impl laravel_rewards::HasPoints) -> laravel::Result<()> {
/// laravel_rewards::Rewards::award(&user, 50).for_("signup").await?;
/// laravel_rewards::testing::assert_awarded_for(&user, "signup").await;
/// # Ok(()) }
/// ```
pub async fn assert_awarded_for<M: HasPoints>(owner: &M, reason: &str) {
    let earned = earned(owner).await;
    assert!(
        earned
            .iter()
            .any(|entry| entry.reason.as_deref() == Some(reason)),
        "expected an award for {reason:?}, but the awards were {:?}",
        awards(&earned)
    );
}

/// Assert `owner` was awarded no points at all.
///
/// ```no_run
/// # async fn example(user: impl laravel_rewards::HasPoints) {
/// laravel_rewards::testing::assert_not_awarded(&user).await;
/// # }
/// ```
pub async fn assert_not_awarded<M: HasPoints>(owner: &M) {
    let earned = earned(owner).await;
    assert!(
        earned.is_empty(),
        "expected no awards, but the awards were {:?}",
        awards(&earned)
    );
}

/// Assert `owner` can spend `points`, as [`HasPoints::points`] counts them.
///
/// ```no_run
/// # async fn example(user: impl laravel_rewards::HasPoints) -> laravel::Result<()> {
/// laravel_rewards::Rewards::award(&user, 50).await?;
/// laravel_rewards::Rewards::deduct(&user, 20).await?;
/// laravel_rewards::testing::assert_balance(&user, 30).await;
/// # Ok(()) }
/// ```
pub async fn assert_balance<M: HasPoints>(owner: &M, points: i64) {
    let balance = read(owner.points().await);
    assert_eq!(
        balance, points,
        "expected a balance of {points} points, but it was {balance}"
    );
}

/// Assert `owner` redeemed `reward`, and the redemption wasn't released: its points are held or
/// spent.
///
/// ```no_run
/// use laravel_rewards::prelude::*;
///
/// # async fn example(user: impl HasPoints, coffee: Reward) -> laravel::Result<()> {
/// Rewards::redeem(&user, &coffee).await?;
/// laravel_rewards::testing::assert_redeemed(&user, &coffee).await;
/// # Ok(()) }
/// ```
pub async fn assert_redeemed<M: HasPoints>(owner: &M, reward: &Reward) {
    let account = read(owner.points_account().await);
    let redeemed = match account {
        Some(account) => read(
            Redemption::query()
                .filter(
                    Redemption::account_id.eq(account.id)
                        & Redemption::reward_id.eq(reward.id)
                        & Redemption::status.ne(RedemptionStatus::Released),
                )
                .exists()
                .await,
        ),
        None => false,
    };
    assert!(
        redeemed,
        "expected a redemption of {:?} that wasn't released, but there was none",
        reward.name
    );
}

/// `owner`'s earned entries, newest first.
async fn earned<M: HasPoints>(owner: &M) -> Vec<LedgerEntry> {
    read(
        owner
            .points_history()
            .filter(LedgerEntry::kind.eq(EntryKind::Earned))
            .get()
            .await,
    )
}

/// The awards in `earned`, as `(points, reason)`, for a failure to show.
fn awards(earned: &[LedgerEntry]) -> Vec<(i64, Option<&str>)> {
    earned
        .iter()
        .map(|entry| (entry.points, entry.reason.as_deref()))
        .collect()
}

fn read<T>(result: laravel::Result<T>) -> T {
    result.unwrap_or_else(|error| panic!("couldn't read the rewards tables: {error}"))
}
