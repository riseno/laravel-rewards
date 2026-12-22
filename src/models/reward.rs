use laravel::model::model;
use laravel::time::Timestamp;

/// A reward in the catalog, bought with points: a coupon, store credit, or what the
/// application's own fulfilment hands over. `stock` is `None` for unlimited, and a redemption
/// takes one only while there's one left, so the catalog never oversells.
///
/// ```no_run
/// # async fn example() -> laravel::Result<()> {
/// use laravel_rewards::Reward;
///
/// let catalog = Reward::catalog().get().await?;
/// # Ok(()) }
/// ```
#[cfg_attr(
    feature = "organization",
    laravel_organization::belongs_to_organization
)]
#[model(table = "rewards_rewards")]
#[non_exhaustive]
pub struct Reward {
    pub id: i64,
    /// The organization whose catalog it's in, `0` outside one.
    #[default]
    pub organization_id: i64,
    pub name: String,
    /// What it costs, in points.
    pub cost: i64,
    /// How many are left, or `None` for unlimited.
    pub stock: Option<i64>,
    /// How it's handed over: `coupon`, `credit`, or the name of the application's own.
    pub fulfilment: String,
    /// What it's worth, in minor units of `value_currency`, for a coupon or credit.
    pub value_amount: Option<i64>,
    pub value_currency: Option<String>,
    /// Whether the catalog offers it.
    pub active: bool,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
}
