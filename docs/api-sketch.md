# API sketch

Written before the code, as the owner's rule 1 asks. It shows the public API on one screen, the
concepts it has and the ones it leaves out, and why. The README and `docs/api.md` describe what
shipped. Pass 1 built all of it; "shipped:" marks where the code came out different.

## The whole package in one screen

```rust,ignore
use laravel_rewards::prelude::*;

// Setup: src/app.rs and src/models/user.rs
providers.add(
    RewardsServiceProvider::new()
        .rule(Rule::new("review").points(10).cap(50, Period::Day))           // fixed, capped
        .rule(Rule::new("purchase").per(Money::of("1.00", "USD")?, 1))        // 1 point a dollar
        .tier(Tier::new("silver", 1_000).multiplier(1.25))
        .tier(Tier::new("gold", 5_000).multiplier(1.5).perk("free_shipping"))
        .tier_period(Period::Year)                                            // default: the last 365 days
        .fulfil("tshirt", ShipTshirt)                                         // the app's own fulfilment
        .notify::<User>()                                                     // the two mails
        .ticketing::<User>("purchase")                                        // feature `ticketing`
        .invoices::<User>("purchase"),                                        // feature `invoices`
);
impl HasPoints for User {}

// Earn: the common case is one line
Rewards::award(&user, 50).for_("signup").await?;                  // 50 points, exactly
Rewards::earn(&user, "review").await?;                            // 10 × the tier's multiplier, up to 50 a day
Rewards::earn(&user, "review").multiplier(2.0).await?;           // shipped: 20 on double-points day
Rewards::earn(&user, "purchase").spend(order.total).key(format!("order:{}", order.id)).await?;

// Read
user.points().await?;                                             // 1_240: what can be spent now
user.points_history().get().await?;                               // Vec<LedgerEntry>, newest first
user.tier().await?;                                               // Some(Tier "silver")
user.has_perk("free_shipping").await?;                            // false

// Spend
Rewards::deduct(&user, 200).for_("donation").await?;              // Err(NotEnoughPoints) when short
let coffee = Reward::make("Free coffee", 500).stock(100).save().await?;
let redemption = Rewards::redeem(&user, &coffee).await?;          // held, then fulfilled: a coupon code
redemption.code;                                                  // Some("K7Q2-M9XA")
Rewards::use_coupon("K7Q2-M9XA").await?;                          // at the till; Err(CouponUsed) twice

// Refunds take back what they earned
Rewards::reverse(&user, format!("order:{}", order.id)).await?;                    // all of it
Rewards::reverse(&user, format!("order:{}", order.id)).refund(part).key(format!("refund:{}", refund.id)).await?;

// Schedule (registered by the provider): rewards:expire hourly, rewards:tiers daily

// Tests
laravel_rewards::testing::assert_awarded(&user, 50).await;
laravel_rewards::testing::assert_balance(&user, 1_240).await;
```

## Concepts, and only these

| Concept | What it is |
| --- | --- |
| `HasPoints` | A trait for the models that collect points, as Cashier's `Billable` |
| `Rewards` | The facade: `award`, `earn`, `deduct`, `reverse`, `redeem`, `fulfil`, `release`, `use_coupon` |
| `PointsAccount` | A model: one owner's balance, what it has earned, and its tier |
| `LedgerEntry` | A model: one row of the append-only ledger, with a reason, metadata and a key |
| `Rule` | A way to earn: fixed points, or points per amount spent, with an optional cap per period |
| `Tier` | A level reached by points earned over a period, with a multiplier and perks |
| `Period` | `Day`, `Week`, `Month`, `Year` (calendar, UTC, or a cap's `.in_timezone(..)`), `Days(n)` (rolling), `Lifetime` |
| `Reward`, `Redemption` | Models: a catalog item with a cost and stock, and one customer's claim on it |
| `Fulfils`, `Fulfilment` | The app's hook that hands a reward over, and what it did; built-in `Coupon` and `Credit` |
| `Reversal` | What a refund does when the points are spent: `AllowNegative` (default) or `UpToBalance` |
| `RewardsConfig` | The settings, from `REWARDS_*` variables |
| Events | `PointsEarned`, `PointsSpent`, `PointsExpired`, `PointsReversed`, `PointsExpiringSoon`, `TierChanged`, `RewardRedeemed` |
| Mail | `PointsExpiringMail`, `TierChangedMail`, from overridable views |

## Names, and why

- **`award(&user, 50).for_("signup")`**: the owner's line. `for` is a keyword, so the method is
  `for_`. `award` gives exactly the points named, and `earn` applies a rule: the multiplier, the
  cap, and the rule's name as the reason. These are two tasks, and each has one way.
- **`deduct`** for points taken out by hand, **`redeem`** for a catalog reward, **`reverse`** for
  a refund. Each is a builder that is awaited.
- **`key`**: every entry can carry an idempotency key, unique per account. A second call with the
  same key returns the first entry and dispatches no event, so a webhook delivered twice awards
  once. Integrations set it from the source id.
- **`Reward::make(..)`**: `#[model]` already gives every model a `create()`, so the builder takes
  Laravel's other word, as laravel-invoices' `Invoice::make()` does.
- **`earn` and `reverse` return `Option<LedgerEntry>`**: a spend that rounds to 0 points, or a
  refund with nothing left to take back, writes nothing and isn't an error. `award` and `deduct`
  name their points, so they always write one entry.

## Every public item

`✓` marked what the foundation step built; pass 1 built the rest with these signatures.

### Setup

```rust,ignore
RewardsServiceProvider::new() -> Self                                          // ✓
    .rule(Rule) -> Self                                                        // ✓ replaces a rule of the same name
    .tier(Tier) -> Self                                                        // ✓ any order
    .tier_period(Period) -> Self                                               // ✓ default Period::Days(365)
    .fulfil(name: &str, impl Fulfils) -> Self                                  // a reward's `fulfilment` names it
    .notify::<M: HasPoints + ReceivesMail>() -> Self                           // sends the two mails to M
    .ticketing::<M: HasPoints>(rule: &str) -> Self                             // feature `ticketing`
    .invoices::<M: HasPoints>(rule: &str) -> Self                              // feature `invoices`

Rule::new(name) -> Self  .points(i64)  .per(Money, i64)  .cap(i64, Period)  .name() -> &str   // ✓
    .in_timezone(impl Into<String>) -> Self                                    // ✓ shipped: a cap's days from midnight there
Rewards::earn(..) -> PendingEarn  .spend(Money)  .multiplier(f64)  .metadata(json)  .key(key)  // ✓ shipped: .multiplier
Reward::catalog() -> Builder<Reward>                                          // ✓ the current organization's active rewards
Tier::new(name, points: i64) -> Self  .multiplier(f64)  .perk(name)                          // ✓ pub name, points, perks
Period::{Day, Week, Month, Year, Days(u32), Lifetime}                                         // ✓

impl HasPoints for User {}                                                     // ✓ Key: u64 or i64
```

Boot refuses, with an error that names the setting to fix: a rule of 0 points or less, `per` an
amount of 0 or less, a cap of 0 or less, two tiers of one name or one number of points, a
multiplier of 0 or less, and a `REWARDS_*` number of days out of range.

### Settings (`RewardsConfig`, ✓)

| Variable | Default | What it sets |
| --- | --- | --- |
| `REWARDS_EXPIRE_AFTER_DAYS` | `365` | How long earned points last; `0` for never |
| `REWARDS_EXPIRY_WARNING_DAYS` | `14` | How long before points expire the customer is told; `0` for never |
| `REWARDS_ROUNDING` | `down` | How a spend's points, a multiplier and a partial refund round |
| `REWARDS_REVERSAL` | `allow_negative` | What a refund does when its points are spent: `allow_negative` or `up_to_balance` |
| `REWARDS_TIER_GRACE_DAYS` | `30` | How long a customer keeps a tier they no longer qualify for |

### Points

```rust,ignore
Rewards::award(&M, i64) -> PendingPoints                                       // ✓ Earned, expires, PointsEarned
Rewards::deduct(&M, i64) -> PendingPoints                                      // ✓ Spent, PointsSpent; Err(NotEnoughPoints)
PendingPoints .for_(reason) .metadata(serde_json::Value) .key(key)             // ✓ awaits to LedgerEntry

Rewards::earn(&M, rule: impl Into<String>) -> PendingEarn                      // Err(UnknownRule), Err(CapReached)
PendingEarn .spend(Money) .metadata(Value) .key(key)                           // awaits to Option<LedgerEntry>

Rewards::reverse(&M, key: impl Into<String>) -> PendingReversal                // Err(NotEarned)
PendingReversal .refund(Money) .for_(reason) .key(key)                         // awaits to Option<LedgerEntry>

user.points() -> i64                                       // ✓ balance less what has expired
user.points_history() -> db::Builder<LedgerEntry>          // ✓ newest first
user.points_account() -> Option<PointsAccount>             // ✓
user.tier() -> Option<Tier>                                // ✓ reads PointsAccount.tier
user.has_perk(&str) -> bool                                // ✓
account.owner::<M>() -> Option<M>                          // ✓
```

- `earn` gives the rule's points, or `per`'s points for each whole amount of `.spend(..)`, times
  the account's tier multiplier, rounded once with `REWARDS_ROUNDING`. The reason is the rule's
  name. A cap counts the points of the `Earned` entries with that reason since the period
  started, under the account's lock: earning past it gives what's left, and with nothing left
  it fails with `CapReached`. A spend in another currency than `per`'s fails with
  `WrongCurrency`, and a `per` rule without `.spend(..)` with `Invalid`.
- `reverse(&user, key)` takes back the `Earned` entry the owner earned with `key`, all of it, or
  with `.refund(part)` the share `part` is of the entry's spend. Shares add up: the points taken
  back after each refund are the rounded share of all the refunds so far, less what was taken
  already, so refunds that add up to the spend take back every point. Its own key defaults to
  `reverse:{key}`, so one full reversal happens once; each partial refund gives its own. The
  entry is `Reversed`, with `reverses` set, the earned entry's `expires_at`, and the refund in
  `spend_amount`. Points past their `expires_at` are gone already, so a refund after that takes
  none back. With `Reversal::UpToBalance` it takes no more than the account can spend and
  forgives the rest, which counts as taken back.

### Rewards and redemption

```rust,ignore
Reward::make(name, cost: i64) -> PendingReward
PendingReward .stock(i64) .coupon(Money) .credit(Money) .fulfilled_by(name) .inactive()   // awaits or .save() to Reward
Reward fields: name, cost, stock: Option<i64>, fulfilment, value_amount, value_currency, active   // ✓
reward.value() -> Option<Money>

Rewards::redeem(&M, &Reward) -> PendingRedemption          // .key(key); awaits to Redemption
Rewards::fulfil(&Redemption) -> Redemption                 // for a fulfilment that said Later
Rewards::release(&Redemption) -> Redemption                // gives the points and the stock back
Rewards::use_coupon(code: &str) -> Redemption              // Err(CouponUsed), Err(UnknownCoupon)
Redemption fields: account_id, reward_id, points, status, code, fulfilled_at, released_at, used_at   // ✓
RedemptionStatus::{Held, Fulfilled, Released}              // ✓

pub trait Fulfils: Send + Sync + 'static {
    /// Hand `redemption` of `reward` over.
    fn fulfil(&self, redemption: &Redemption, reward: &Reward)
        -> impl Future<Output = laravel::Result<Fulfilment>> + Send;
}
#[non_exhaustive] pub enum Fulfilment { Done, Code(String), Later }
pub struct Coupon;   // fulfilment "coupon", the default: a unique code such as K7Q2-M9XA
pub struct Credit;   // fulfilment "credit": Done; the app's RewardRedeemed listener credits reward.value()
```

- `redeem` locks the account, writes off what has expired, refuses an inactive reward
  (`RewardInactive`), takes one of its stock with `stock = stock - 1 WHERE stock > 0`
  (`OutOfStock` when none is left), and spends its cost as a `Redeemed` entry (`NotEnoughPoints`
  when short), all in one transaction, with the redemption `Held`. Its fulfilment then runs
  after the commit: `Done` or `Code` fulfils it and dispatches `RewardRedeemed`, `Later` leaves it
  held for `Rewards::fulfil`, and an error releases it and is returned.
- `release` writes a `Released` entry of its points, which expire as points earned now do, and
  gives its stock back. `fulfil` and `release` change only a `Held` redemption: otherwise they
  fail with `AlreadyFulfilled` or `AlreadyReleased`.
- `use_coupon` marks a fulfilled coupon used with one conditional update, so two tills can't both
  take it.

### Events (✓)

| Event | Fields | When |
| --- | --- | --- |
| `PointsEarned` | `account`, `entry` | an award, an earn, an integration's earn |
| `PointsSpent` | `account`, `entry` | a deduction |
| `PointsExpired` | `account`, `entry` | expiry writes off points |
| `PointsReversed` | `account`, `entry` | a refund takes points back |
| `PointsExpiringSoon` | `account`, `points: i64`, `expires_at: Timestamp` | `rewards:expire`, once per lot |
| `TierChanged` | `account`, `from: Option<String>`, `to: Option<String>` | up at once, down after the grace (shipped: at once for a reversal) |
| `RewardRedeemed` | `account`, `redemption`, `reward` | a redemption is fulfilled |

Each is dispatched inside the transaction that wrote it, so it's heard once it commits.

### Mail

`.notify::<User>()` listens to `PointsExpiringSoon` and `TierChanged`, finds the owner with
`account.owner::<User>()`, and sends `PointsExpiringMail` or `TierChangedMail`. The views are
`rewards::mail.points-expiring` and `rewards::mail.tier-changed`. An app overrides them by placing
its own at `resources/views/vendor/rewards/mail/points-expiring.html` and `tier-changed.html`.

### Commands (registered and scheduled by the provider)

- `rewards:expire`, hourly: each account with points past their expiry is locked and written off
  in its own transaction, then warned of the points that expire within
  `REWARDS_EXPIRY_WARNING_DAYS`. `warned_until` keeps a lot from being warned of twice.
- `rewards:tiers`, daily: each account with a tier is locked and re-evaluated, so it drops a tier
  once its grace ends.

### Integrations (optional features)

| Feature | Earns on | Key | Takes back on | Key |
| --- | --- | --- | --- | --- |
| `ticketing` | `OrderPaid`: the rule on the order's total, for `user_id` (shipped: less the refunds it has by then, which take nothing back when heard) | `ticketing_order:{order_id}` | `RefundIssued`: `.refund(amount)` | `ticketing_refund:{refund_id}` |
| `invoices` | `InvoicePaid`: the rule on the invoice's total less its credit notes, for a buyer whose `buyer_type` is `M`'s table, in its `organization_id` (shipped: the sketch had the whole total, in the current organization); nothing for one laravel-ticketing made from an order (shipped: added) | `invoice:{id}` | `InvoiceCredited`: `.refund(credit_note total)` | `credit_note:{id}` |

An event whose owner isn't an `M`, or no longer exists, earns nothing. Shipped: with `organization`, ticketing orders and their refunds always land outside any organization (`0`), whichever is current when the outbox publishes, since orders carry none.

### Organizations (feature `organization`)

Accounts and rewards belong to the current `Organization`, `0` outside one, so each organization
runs a program of its own: its own balances, tiers and catalog, with the app's rules.

### Testing

```rust,ignore
laravel_rewards::testing::assert_awarded(&user, 50).await;             // an Earned entry of 50 points
laravel_rewards::testing::assert_awarded_for(&user, "signup").await;   // an Earned entry with that reason
laravel_rewards::testing::assert_not_awarded(&user).await;
laravel_rewards::testing::assert_balance(&user, 1_240).await;          // user.points()
laravel_rewards::testing::assert_redeemed(&user, &reward).await;
```

They read the test's database, so they work across `laravel::event::fake()`.

### Errors (✓)

`Error`, with `RewardsError` on `laravel::Error` (`error.is_not_enough_points()` and one `is_*`
for each), `Error::from_laravel(&error)`, `error.message()` for the customer, and `error.code()`.
Variants: `NotEnoughPoints`, `CapReached`, `UnknownRule`, `WrongCurrency`, `OutOfStock`,
`RewardInactive`, `AlreadyFulfilled`, `AlreadyReleased`, `CouponUsed`, `UnknownCoupon`,
`NotEarned`, `Invalid`, `Config`, `Money`.

## Exact and race-free

- Each account has a cached `balance`. Every change to it runs in one transaction with its
  ledger row: the account row is locked (an `UPDATE` of the row, which takes the row lock on
  SQLite, PostgreSQL and MySQL alike), the entry is inserted with the balance after it, and the
  balance is written. No change can land between the read and the write.
- Spending, redeeming and expiring check the balance under that lock, so the balance never goes
  below zero. Only `reverse` with `Reversal::AllowNegative` may take it below zero.
- A unique index on `(account_id, key)` backs up idempotency, and a server that loses the race
  reads the winner's entry.
- Stock is a conditional update (`stock = stock - 1 WHERE stock > 0`), so it never oversells.
- Expiry needs no per-lot state. Under FIFO the points left are the newest, so what has expired
  is `balance − live` when that is positive, where `live` is the points of the `Earned`,
  `Reversed` and `Released` entries whose `expires_at` hasn't passed. Each account is expired in
  its own transaction under its lock, so any number of servers can run `rewards:expire` at once.

## Not in the API, on purpose

- **Rules or tiers per organization**: with the `organization` feature, each organization has its
  own accounts, and the rules are the app's.
- **Transfers between customers**, **points purchase**, **referral codes**: no API yet.
- **Badges, streaks and leaderboards**: a later pass.
- **A reward's price in money**: rewards cost points. `Credit` carries the money value for the
  app's wallet.
- **Clawing back spent points after they'd have expired**: a refund after the earned entry's
  `expires_at` takes none back.
