# laravel-rewards

Loyalty points for [Laravel Rust](https://github.com/laravel/rust-framework): an append-only ledger
that stays exact when many servers write it at once, earning rules with caps, points that expire
oldest first, refunds that take points back, tiers with perks, and a rewards catalog that never
oversells. With the `organization` feature each laravel-organization organization runs a program of
its own; with `ticketing` and `invoices`, paid orders and invoices earn by themselves.

## At a glance

```rust,no_run
# use laravel_rewards::prelude::*;
# #[laravel::model::model] pub struct User { pub id: u64, pub email: String }
# impl HasPoints for User {}
# async fn example(providers: &mut laravel::foundation::Providers, user: User) -> laravel::Result<()> {
// Register the provider with your rules and tiers (src/app.rs)
providers.add(
    RewardsServiceProvider::new()
        .rule(Rule::new("review").points(10).cap(50, Period::Day))
        .rule(Rule::new("purchase").per(Money::of("1.00", "USD").expect("a dollar"), 1))
        .tier(Tier::new("gold", 5_000).multiplier(1.5).perk("free_shipping")),
);

// Award exact points, or earn by a rule: a point a dollar, times the tier's multiplier
Rewards::award(&user, 100).for_("signup").await?;
Rewards::earn(&user, "purchase").spend(Money::of("42.50", "USD")?).key("order:7").await?;

// Spend them by hand, or on a reward from the catalog
Rewards::deduct(&user, 20).for_("donation").await?;
let coffee = Reward::make("Free coffee", 50).stock(100).save().await?;
let redemption = Rewards::redeem(&user, &coffee).await?;   // redemption.code: Some("K7Q2-M9XA")

// Read the balance and the ledger
let points = user.points().await?;
let history = user.points_history().limit(20).get().await?;
# Ok(()) }
```

Every type, method, event, table and message is in the [reference](docs/api.md).

## Contents

- [Install](#install)
- [Earn and spend points](#earn-and-spend-points)
- [Take points back on a refund](#take-points-back-on-a-refund)
- [Expiry and the schedule](#expiry-and-the-schedule)
- [Tiers and perks](#tiers-and-perks)
- [Rewards and redemption](#rewards-and-redemption)
- [Organizations](#organizations)
- [Orders and invoices](#orders-and-invoices)
- [Tell the customer](#tell-the-customer)
- [Test your app](#test-your-app)
- [Many servers at once](#many-servers-at-once)
- [Not supported yet](#not-supported-yet)
- [Testing the crate](#testing-the-crate)

## Install

```toml
[dependencies]
laravel-rewards = "0.5"
# laravel-rewards = { version = "0.5", features = ["organization", "ticketing", "invoices"] }
```

laravel-rewards 0.5 is for laravel-rust 0.7; 0.4 is for laravel-rust 0.5; 0.3 and 0.2 are for laravel-rust 0.4; 0.1 is for laravel-rust 0.3.

```rust,no_run
# use laravel::Application;
// src/app.rs
Application::configure().with_providers(|providers| {
    // With its rules and tiers, as below: the closure returns (), so .expect(..) a rule's Money
    providers.add(laravel_rewards::RewardsServiceProvider::new());
});
```

```rust,no_run
// src/models/user.rs: the model that collects points, as Cashier's Billable is
use laravel::model::model;
use laravel_rewards::HasPoints;

#[model]
pub struct User {
    pub id: u64,
    pub email: String,
}

impl HasPoints for User {}
```

Any model collects points the same way, whatever its key: a `u64`, an `i64`, a `Uuid`, a `Ulid`
or a `String`, as a family's kid without an account below.

Then `cargo run -- migrate`: the package keeps four tables, `rewards_accounts`, `rewards_entries`,
`rewards_rewards` and `rewards_redemptions`. It needs Laravel Rust 0.7 with a database (SQLite,
PostgreSQL or MySQL), and the scheduler's cron entry, as points expire and tiers move on a
schedule the package registers itself:

```text
* * * * * cd /path/to/your-app && ./your-app schedule:run >> /dev/null 2>&1
```

## Earn and spend points

```rust,no_run
# use laravel_rewards::prelude::*;
# #[laravel::model::model] pub struct User { pub id: u64, pub email: String }
# impl HasPoints for User {}
# async fn example(providers: &mut laravel::foundation::Providers, user: User) -> laravel::Result<()> {
providers.add(
    RewardsServiceProvider::new()
        .rule(Rule::new("review").points(10).cap(50, Period::Day))   // 10 a review, 50 a day
        .rule(Rule::new("coffee").points(10).cap(10, Period::Day).in_timezone("America/New_York")) // New York's day
        .rule(Rule::new("purchase").per(Money::of("1.00", "USD").expect("a dollar"), 1)), // a point a dollar
);

Rewards::award(&user, 500).for_("welcome").key("welcome").await?;   // once, however often it runs
Rewards::earn(&user, "review").await?;                               // None when it gives 0
Rewards::earn(&user, "purchase")
    .spend(Money::of("42.50", "USD")?)                               // 42 points
    .metadata(serde_json::json!({ "order": 7 }))
    .key("order:7")
    .await?;
Rewards::earn(&user, "review").multiplier(2.0).await?;               // 20 on double-points day

match Rewards::deduct(&user, 300).for_("donation").await {
    Ok(entry) => println!("{} points left", entry.balance),
    Err(error) if error.is_not_enough_points() => println!("not enough points"),
    Err(error) => return Err(error),
}
# Ok(()) }
```

- **Rules** have a name: `.points(n)` gives `n` each time, `.per(amount, n)` gives `n` for each
  whole `amount` of the spend, in its currency only. Rules multiply by the tier's multiplier and
  round once, as `REWARDS_ROUNDING` says (`down` unless set); `award` gives exactly what it names.
- **Multipliers**: `.multiplier(2.0)` on an earn, for a bonus such as double points on Mondays,
  stacks with the tier's: 10 points in a tier of `1.5` are 30. A multiplier of 0 or less is
  `Invalid`.
- **Caps**: `.cap(50, Period::Day)` gives what's left of the cap, multiplied points too, then
  fails with `CapReached`. `Period::Day`, `Week` (from Monday), `Month` and `Year` are calendar
  periods from midnight in UTC, or in the shop's zone with `.in_timezone("America/New_York")`,
  where a day is 23 or 25 hours when the clocks change. `Period::Days(30)` is the 30 days before
  now and `Period::Lifetime` all time, in any zone. `CapReached`'s `resets_at` is when the rule
  gives again, and its `timezone` the zone the cap counts in.
- **Adjustments**: `award(n)` puts points up and `deduct(n)` takes them down, each `.for_(reason)`.
  A deduction is a `Spent` entry and fires `PointsSpent`, as any spend does, so an admin's
  correction is told apart by its reason.
- **Keys** make a change once: a second call with the key returns the first entry, whatever its
  multiplier, so a retried job or webhook never pays twice. A key one kind of change used, such
  as an award, is `Invalid` for another, such as a deduction. A rule's key is also what a refund
  takes back by.
- **The balance**: `user.points()` is what they can spend now, less what has expired.
  `user.points_history()` is a query on their ledger, newest first, for `.limit(..)`,
  `.paginate(..)` and filters; `user.points_account()` holds the cached balance and tier. The
  ledger only grows: an entry can't be updated or deleted, and every change is an entry of its
  own (`Earned`, `Spent`, `Redeemed`, `Released`, `Expired`, `Reversed`).
- **Errors** say what to change, and `error.is_not_enough_points()`, `is_cap_reached()` and the
  others on `laravel::Error` test for them. Returned from a handler with `?`, the customer's own
  are a 422 (`{"message": "You have 120 points, and this needs 500.", "error":
  "not_enough_points", "balance": 120, "needed": 500}` to a JSON request); an unknown rule is a 500.
  Nothing is written when a change fails.

## Take points back on a refund

```rust,no_run
# use laravel_rewards::prelude::*;
# #[laravel::model::model] pub struct User { pub id: u64, pub email: String }
# impl HasPoints for User {}
# async fn example(user: User) -> laravel::Result<()> {
Rewards::earn(&user, "purchase").spend(Money::of("100.00", "USD")?).key("order:7").await?; // 100

Rewards::reverse(&user, "order:7")                // what "order:7" earned
    .refund(Money::of("30.00", "USD")?)           // takes back 30
    .key("refund:1")
    .await?;
Rewards::reverse(&user, "order:7").await?;        // takes back the 70 left
# Ok(()) }
```

- A refund takes back its share of the spend. Shares add up, so refunds that add up to the spend
  take back everything, however each rounds: one too small for a point writes an entry of 0 that
  the next counts. Without `.refund(..)` it takes back all that's left.
- Each reversal happens once: for its `.key(..)`, or `reverse:{key}` without one. A key that took
  back another key's points is `Invalid`.
- Points that expired, or that were taken back already, write nothing and return `None`.
- Points that were spent already make the balance negative, which is the only way one goes below
  0. With `REWARDS_REVERSAL=up_to_balance` it takes back what the balance has and records the rest
  as `{"forgiven": n}` in the entry's metadata.
- It fails with `NotEarned` for a key nothing earned with, and with `Invalid` for a refund of
  points from a `.points(n)` rule, which weren't for a spend.

## Expiry and the schedule

```rust,no_run
use laravel::Application;
use laravel_rewards::{Reversal, RewardsConfig};

let app = Application::configure().with_config(|config, _| {
    let rewards = config.section_mut::<RewardsConfig>();
    rewards.expire_after_days = 730;               // or REWARDS_EXPIRE_AFTER_DAYS=730
    rewards.reversal = Reversal::UpToBalance;      // or REWARDS_REVERSAL=up_to_balance
});
```

- Points expire `REWARDS_EXPIRE_AFTER_DAYS` after they're earned (365, `0` for never), and the
  oldest are spent first, so only what's left of each lot expires. `user.points()` leaves expired
  points out at once.
- `rewards:expire` runs hourly: it writes an `Expired` entry for what has expired, and dispatches
  `PointsExpiringSoon` once for each lot `REWARDS_EXPIRY_WARNING_DAYS` before it expires (14, `0`
  for never). `rewards:tiers` runs daily, checking each account with a tier as its earned points
  age out of the tier period.
- The package schedules both itself, so the application needs only the cron entry
  [above](#install), or `cargo run -- schedule:work` locally. They're safe on every server at
  once: each account changes in its own locked transaction. `cargo run -- rewards:expire` runs one
  by hand.

## Tiers and perks

```rust,no_run
# use laravel_rewards::prelude::*;
# #[laravel::model::model] pub struct User { pub id: u64, pub email: String }
# impl HasPoints for User {}
# async fn example(providers: &mut laravel::foundation::Providers, user: User) -> laravel::Result<()> {
providers.add(
    RewardsServiceProvider::new()
        .tier(Tier::new("silver", 1_000).multiplier(1.25))
        .tier(Tier::new("gold", 5_000).multiplier(1.5).perk("free_shipping"))
        .tier_period(Period::Days(365)),                 // points earned in the last year
);

let tier = user.tier().await?.map_or("Member".to_owned(), |tier| tier.name);
let shipping = if user.has_perk("free_shipping").await? { 0 } else { 499 };
# Ok(()) }
```

- A tier is reached by the points **earned** over the tier period (365 days unless set):
  spending doesn't lower it, and refunds do.
- It goes up as soon as the points are earned. As points age out of the period, it goes down
  `REWARDS_TIER_GRACE_DAYS` (30) after they left it short, however late `rewards:tiers` runs:
  `tier()`, perks and the multiplier read it as down from then, and a refund or `rewards:tiers`
  records it. A refund that takes it below its tier takes it down at once, as does taking the tier
  out of the program.
- Perks are the tier's own, not inherited: give gold silver's perks too.
- The multiplier applies to rules, to a thousandth: gold's 1.5 makes a 42-point purchase 63.
- Each move dispatches `TierChanged`. Boot refuses a program that names a tier twice, gives two
  tiers the same points, or multiplies by 0, with a message naming the `Tier::new(..)` to fix.

## Rewards and redemption

```rust,no_run
# use laravel_rewards::prelude::*;
# #[laravel::model::model] pub struct User { pub id: u64, pub email: String }
# impl HasPoints for User {}
struct Mug;

impl Fulfils for Mug {
    async fn fulfil(&self, redemption: &Redemption, reward: &Reward) -> laravel::Result<Fulfilment> {
        // Queue the parcel; it calls Rewards::fulfil(&redemption) once it's sent
        Ok(Fulfilment::Later)
    }
}

# async fn example(providers: &mut laravel::foundation::Providers, user: User) -> laravel::Result<()> {
providers.add(RewardsServiceProvider::new().fulfil("mug", Mug));

let coffee = Reward::make("Free coffee", 500).stock(100).save().await?;       // a coupon
let credit = Reward::make("$5 credit", 1_000).credit(Money::of("5.00", "USD")?).save().await?;
let mug = Reward::make("Mug", 2_000).stock(20).fulfilled_by("mug").save().await?;

let redemption = Rewards::redeem(&user, &coffee).await?;   // redemption.code: Some("K7Q2-M9XA")
Rewards::use_coupon("K7Q2-M9XA").await?;                   // at the till, once

let parcel = Rewards::redeem(&user, &mug).key("checkout:12").await?;
Rewards::fulfil(&parcel).await?;                           // sent
Rewards::release(&parcel).await?;                          // or not: the points and stock go back
# Ok(()) }
```

- **Redeeming** holds the points and takes one from stock in one transaction, then runs the
  reward's fulfilment. A reward is sold only while there's stock (`stock` is `None` for
  unlimited), so servers at once never sell the last one twice. It fails with `NotEnoughPoints`,
  `OutOfStock` or `RewardInactive`, and spends nothing.
- **Fulfilments**: `coupon`, the default, gives a unique 8-character code without `0`, `O`, `1`
  or `I`, and `Rewards::use_coupon(code)` marks it used once (`CouponUsed` after). `credit` is done
  at once, for your `RewardRedeemed` listener to credit `reward.value()`. Your own, registered
  with `.fulfil(name, ..)`, answers `Fulfilment::Done`, `Code(..)` or `Later`; an error gives the
  points and the stock back.
- **Held** redemptions wait for `Rewards::fulfil` (fulfilled, then `RewardRedeemed`) or
  `Rewards::release` (the points come back, expiring afresh, and the stock with them). Doing
  either twice is `AlreadyFulfilled` or `AlreadyReleased`, so a job run twice can tell. After
  `Later`, `redeem` returns the redemption as it was before the fulfilment ran, held, even if a
  job on the sync queue fulfilled it since: read it again for its status now.
- **The catalog** is `Reward::catalog()`: the current organization's active rewards, a query to
  `.get()`, `.paginate(..)` or filter. `.inactive()` or `active = false` takes one off sale.

## Organizations

With the `organization` feature, each laravel-organization organization runs a program of its own:
its own accounts, balances, catalog and redemptions, from the current organization.

```toml
[dependencies]
laravel-rewards = { version = "0.5", features = ["organization"] }
laravel-organization = "0.6"
```

```rust,no_run
# #[cfg(feature = "organization")]
# mod example {
# #[laravel::model::model] #[derive(laravel::auth::Authenticatable)] pub struct User { pub id: u64, pub email: String, #[serde(skip)] pub password: laravel::hash::PasswordHash, #[serde(skip)] pub remember_token: Option<laravel::auth::RememberToken> }
use laravel_organization::{HasOrganizations, OrganizationServiceProvider};

impl HasOrganizations for User {}

# fn example(providers: &mut laravel::foundation::Providers) {
// src/app.rs, beside the rewards' provider
providers.add(OrganizationServiceProvider::<User>::new().row_level_security());
// src/routes.rs: route.middleware((Authenticate, IdentifyOrganization)).group(..)
# }
# }
```

Then `ORGANIZATION_PROJECTS=false` if the app has no projects, and `ORGANIZATION_RESOLVERS` for
how a request names its organization: [laravel-organization's
README](https://github.com/riseno/laravel-organization#the-current-organization) has the rest.

```rust,no_run
# #[cfg(feature = "organization")]
# mod example {
# use laravel_rewards::prelude::*;
use laravel::model::model;
use laravel::str::Uuid;
use laravel_organization::{Organization, belongs_to_organization};

// A family's kid, who has no account
#[belongs_to_organization]
#[model]
pub struct Person {
    pub id: Uuid,
    pub organization_id: i64,
    pub name: String,
}

impl HasPoints for Person {}

# async fn example(leo: Person, ice_cream: Reward, smiths: Organization) -> laravel::Result<()> {
// In a request IdentifyOrganization resolved: the current organization's points
Rewards::award(&leo, 10).for_("dishes").await?;
let held = Rewards::redeem(&leo, &ice_cream).await?;   // a fulfilment that answers Later

// Anywhere else, name the organization
smiths.execute(|| Rewards::fulfil(&held)).await?;      // or release: the points come back
let points = smiths.execute(|| leo.points()).await?;
# Ok(()) }
# }
```

- The four models are laravel-organization's scoped models: `Redemption::scoped()` is the
  current organization's redemptions, `.filter(Redemption::status.eq(RedemptionStatus::Held))`
  those still held, and `Scoped<Redemption>` binds a route's. Its guard refuses a query of the
  rewards' tables without `organization_id`, and an organization's export and purge take their
  rows.
- `Rewards::redeem`, `fulfil`, `release` and `use_coupon` find only the current organization's
  rewards, redemptions and coupons: another organization's is a 404, `ModelNotFound` naming the
  `Reward` or `Redemption` as for a deleted one, or `UnknownCoupon`.
- Outside any organization, points go to organization 0, as without the feature.
- A queued job runs in no organization unless its `middleware()` is laravel-organization's
  `InOrganization`, which runs it in the organization that dispatched it: a job that fulfils a
  held redemption needs it. To test one, dispatch it on the sync queue inside
  `acme.execute(|| ShipMerch { .. }.dispatch())`; `app.job(..)` runs it in no organization.
- Rules and tiers are the same for every organization: the provider's.

With `row_level_security()` on PostgreSQL, protect the rewards' tables in a migration of yours,
after the package's, as any scoped model's table:

```rust,no_run
# #[cfg(feature = "organization")]
# mod example {
use laravel::db::Transaction;

// database/migrations/2026_12_22_000000_secure_rewards_tables.rs
pub async fn migrate(tx: &mut Transaction<'_>) -> laravel::Result<()> {
    for table in ["rewards_accounts", "rewards_entries", "rewards_rewards", "rewards_redemptions"] {
        laravel_organization::rls::enable(tx, table).await?;
    }
    Ok(())
}
# }
```

The database then shows each organization its own rows alone, to an application role that's
neither a superuser nor `BYPASSRLS`, and refuses a call outside any organization rather than
return nothing. `rewards:expire` and `rewards:tiers` read every organization's accounts inside
`rls::bypass` and change each one inside its organization, so its listeners hear it there;
`require_row_level_security()` lets the server start only once all four are protected.

## Orders and invoices

```rust,no_run
# #[cfg(all(feature = "ticketing", feature = "invoices"))]
# mod example {
# use laravel_rewards::prelude::*;
# #[laravel::model::model] pub struct User { pub id: u64, pub email: String }
# impl HasPoints for User {}
# fn example(providers: &mut laravel::foundation::Providers) -> laravel::Result<()> {
providers.add(
    RewardsServiceProvider::new()
        .rule(Rule::new("purchase").per(Money::of("1.00", "USD")?, 1))
        .ticketing::<User>("purchase")   // laravel-ticketing: OrderPaid earns, RefundIssued takes back
        .invoices::<User>("purchase"),   // laravel-invoices: InvoicePaid earns, InvoiceCredited takes back
);
# Ok(()) }
# }
```

- **`ticketing`**: a paid order earns the rule for its user on its total less the refunds it has
  by then, never below zero, keyed `ticketing_order:{id}`, and each later refund takes back its
  share, keyed `ticketing_refund:{id}`. With `organization`, that's outside any organization
  (0), whichever is current when the outbox publishes. An order without a user, or whose user is
  gone, earns nothing.
- **`invoices`**: a paid invoice made out to a `User` (`Invoice::make().buyer(&user)`) earns on its
  total less its credit notes, keyed `invoice:{id}`, and each later credit note takes back its
  share, keyed `credit_note:{id}`. With `organization`, that's in the program of the invoice's
  `organization_id`, whichever organization is current. An invoice laravel-ticketing made from an
  order earns nothing, and nor do its credit notes take back: `ticketing` earns the order.
- Both listen through the outbox, which delivers each event at least once on any server, and the
  keys make each earn once. What the package refuses, such as a cap reached, is logged and earns
  nothing; a database error fails the listener, so the outbox tries it again.
- Give the rule a `.per(..)`: a refund takes back the share of the spend it is.

## Tell the customer

```rust,no_run
use laravel::mail::Address;
use laravel::notification::ReceivesMail;
# use laravel_rewards::prelude::*;
# #[laravel::model::model] pub struct User { pub id: u64, pub email: String }
# impl HasPoints for User {}

impl ReceivesMail for User {
    fn mail_address(&self) -> Option<Address> {
        Some(Address::new(&self.email))
    }
}

# fn example(providers: &mut laravel::foundation::Providers) {
providers.add(RewardsServiceProvider::new().notify::<User>());
# }
```

- `.notify::<User>()` queues "40 of your points expire on January 1, 2027" for each
  `PointsExpiringSoon`, and "Your rewards tier has changed" for each `TierChanged`, once the change
  commits. A mail that can't be queued is reported, and the points stay as they are.
- To change them, copy the package's `resources/views/mail/points-expiring.html` and
  `tier-changed.html` to your `resources/views/vendor/rewards/mail/`.
- For anything else, listen for the events, each dispatched once its change commits:
  `PointsEarned`, `PointsSpent`, `PointsExpired`, `PointsReversed`, `PointsExpiringSoon`,
  `TierChanged` and `RewardRedeemed`, each with the `account` after it.

## Test your app

```rust,no_run
# use laravel_rewards::prelude::*;
# #[laravel::model::model] pub struct User { pub id: u64, pub email: String }
# impl HasPoints for User {}
use laravel_rewards::PointsEarned;
use laravel_rewards::testing::{assert_awarded_for, assert_balance, assert_redeemed};

# async fn example(user: User, coffee: Reward) -> laravel::Result<()> {
let events = laravel::event::fake();
// Sign the user up, and redeem a coffee...
assert_awarded_for(&user, "signup").await;
assert_balance(&user, 0).await;
assert_redeemed(&user, &coffee).await;
events.assert_dispatched::<PointsEarned>();
# Ok(()) }
```

`assert_awarded(&user, 50)`, `assert_awarded_for`, `assert_not_awarded`, `assert_balance` and
`assert_redeemed` read the test's database, so they hold under `laravel::event::fake()` too, and
fail with what there was. `mail::fake()` sees the mails `.notify()` queues. The package reads
`laravel::now()`, so `app.travel_to(..)` and `app.travel(..)` move caps, expiry and tiers. With
`organization` they read the current organization's: `acme.execute(|| async {
assert_balance(&user, 400).await; Ok(()) })` checks Acme's.

## Many servers at once

```rust,no_run
# use laravel_rewards::prelude::*;
# #[laravel::model::model] pub struct User { pub id: u64, pub email: String }
# impl HasPoints for User {}
# async fn example(user: User) -> laravel::Result<()> {
// 100 points, and two servers spend 80 at once: one does, the other gets NotEnoughPoints
let (first, second) = tokio::join!(Rewards::deduct(&user, 80), Rewards::deduct(&user, 80));
# Ok(()) }
```

- Each change locks the account's row, writes its entry and moves the cached balance in one
  transaction, tried again on a deadlock, so no point is lost or spent twice. Inside a transaction
  of yours, it's a savepoint of it.
- Stock is taken only while there's some, in the same transaction, and coupons and keys are
  unique indexes.
- Events are dispatched inside the transaction and heard once it commits, never for one that
  rolled back.
- `tests/distributed.rs` runs ten servers on one account and one reward at once, on SQLite,
  PostgreSQL and MySQL: the balance never goes below zero, the stock never oversells, and the
  ledger adds up to the balance.
- The snippet is what two servers do. Your app's `cargo test` runs each test in one transaction
  that's never committed, so requests at once take turns there: race servers on a real database
  to see it, as `tests/distributed.rs` does with a committed database of its own.

## Not supported yet

- Ticketing points per organization: laravel-ticketing's orders carry no organization, so orders
  always earn outside any (0).
- laravel-ticketing's `RefundFailed` isn't heard.
- A refund of points from a `.points(n)` rule is refused and logged, by the integrations too.

## Testing the crate

`cargo test --all-features` runs everything on SQLite. [docs/api.md](docs/api.md#testing-the-crate)
says how to run it on PostgreSQL and MySQL, as CI does.

## License

MIT
