#[cfg(feature = "organization")]
use laravel::model::Draft;
use laravel::model::{Changes, Hooks, model};
use laravel::prelude::*;
use laravel::time::Timestamp;
use serde::{Deserialize, Serialize};

use crate::Error;

/// What a ledger entry records. Credits are positive and debits negative, but for a reversal,
/// which takes back what it reverses.
///
/// ```
/// use laravel_rewards::EntryKind;
///
/// assert_eq!(EntryKind::default(), EntryKind::Earned);
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, Enum)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum EntryKind {
    /// Points awarded, or earned by a rule.
    #[default]
    Earned,
    /// Points deducted by hand.
    Spent,
    /// Points held by a redemption of a reward.
    Redeemed,
    /// The points of a redemption given back.
    Released,
    /// Points that reached their expiry unspent.
    Expired,
    /// Earned points taken back by a refund.
    Reversed,
}

/// One row of the append-only ledger: points in or out of an account, with the balance after
/// it, a reason, metadata, and an idempotency key unique to the account. An entry is never
/// changed or deleted: a mistake is corrected by a new one, such as a reversal.
///
/// ```no_run
/// use laravel_rewards::prelude::*;
///
/// # async fn example(user: impl HasPoints) -> laravel::Result<()> {
/// for entry in user.points_history().limit(20).get().await? {
///     println!("{:?} {} ({}), {} left", entry.kind, entry.points, entry.reason.unwrap_or_default(), entry.balance);
/// }
/// # Ok(()) }
/// ```
#[cfg_attr(
    feature = "organization",
    laravel_organization::belongs_to_organization
)]
#[model(table = "rewards_entries", hooks)]
#[non_exhaustive]
pub struct LedgerEntry {
    pub id: i64,
    pub account_id: i64,
    /// Its account's organization, `0` outside one.
    pub organization_id: i64,
    #[default]
    pub kind: EntryKind,
    /// Signed: positive in, negative out.
    pub points: i64,
    /// The account's balance after this entry.
    pub balance: i64,
    /// Why, such as `signup` or the rule's name.
    pub reason: Option<String>,
    /// The application's own details, such as the order: a JSON object, `{}` for none.
    pub metadata: serde_json::Value,
    /// The key that makes it once only: a second call with the key returns this entry.
    pub idempotency_key: Option<String>,
    /// When the points it earned expire, for an entry that earns them.
    pub expires_at: Option<Timestamp>,
    /// For a reversal, the entry it takes back.
    pub reverses: Option<i64>,
    /// The spend it was earned on, in minor units, for a rule's spend or a refund of one.
    pub spend_amount: Option<i64>,
    /// The spend's currency code.
    pub spend_currency: Option<String>,
    pub created_at: Timestamp,
}

/// The ledger is append-only, so the model refuses to change or delete an entry.
impl Hooks for LedgerEntry {
    #[cfg(feature = "organization")]
    async fn creating(entry: &mut Draft<Self>) -> laravel::Result<()> {
        laravel_organization::hooks::creating(entry)
    }

    async fn updating(&mut self, _changes: &Changes<Self>) -> laravel::Result<()> {
        Err(append_only(self.id).into())
    }

    async fn deleting(&self) -> laravel::Result<()> {
        Err(append_only(self.id).into())
    }
}

fn append_only(id: i64) -> Error {
    Error::invalid(format!(
        "Ledger entry {id} can't change: the ledger is append-only, so correct it with a new entry, such as Rewards::reverse() or Rewards::award()"
    ))
}
