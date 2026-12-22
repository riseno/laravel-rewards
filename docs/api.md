# laravel-rewards reference

The [README](../README.md) shows each task; this is every public item, what the package stores
and dispatches, and how to test it.

- [Setup](#setup)
- [Points](#points)
- [Rewards and redemption](#rewards-and-redemption)
- [Models](#models)
- [Events](#events)
- [Mail](#mail)
- [Commands](#commands)
- [laravel-ticketing and laravel-invoices](#laravel-ticketing-and-laravel-invoices)
- [Organizations](#organizations)
- [Testing your app](#testing-your-app)
- [Errors](#errors)
- [Tables and settings](#tables-and-settings)
- [Testing the crate](#testing-the-crate)

`use laravel_rewards::prelude::*;` brings in `Rewards`, `HasPoints`, the models, `Rule`, `Tier`,
`Period`, `Reversal`, `Fulfils`, `Fulfilment`, `Coupon`, `Credit`, `Error`, `RewardsError` and the
provider, with laravel-currency's `Money`, `Currency` and `Rounding`.

## Setup

| Item | Does |
| --- | --- |
| `RewardsServiceProvider::new()` | The migrations, the hourly `rewards:expire` and daily `rewards:tiers`, and JSON for the package's refusals; no rules or tiers, which `award` and `deduct` don't need |
| `.rule(Rule)` | Adds a rule, or replaces the one of its name |
| `.tier(Tier)` | Adds a tier, in any order: an account stands in the highest it has earned |
| `.tier_period(Period)` | What a tier counts its points over: `Period::Days(365)` unless set |
| `.fulfil(name, impl Fulfils)` | Registers a fulfilment, which `Reward::make(..).fulfilled_by(name)` uses |
| `.notify::<M>()` | [Mail](#mail) for `M: HasPoints + ReceivesMail` |
| `.ticketing::<M>(rule)`, `.invoices::<M>(rule)` | [The integrations](#laravel-ticketing-and-laravel-invoices), with features `ticketing` and `invoices` |
| `Rule::new(name)` | A rule `Rewards::earn` names; `.name()` reads it |
| `.points(n)` | `n` points each time |
| `.per(amount: Money, n)` | `n` points for each whole `amount` of the spend, in its currency only |
| `.cap(n, Period)` | At most `n` points a period: what's left, then `CapReached`, with when it gives again |
| `.in_timezone(name)` | Counts the cap's `Day`, `Week`, `Month` and `Year` from midnight in the IANA zone `name`, such as `"America/New_York"`, instead of UTC, clock changes included; `Days(n)` and `Lifetime` count the same in any zone |
| `Period` | `Day`, `Week` (from Monday), `Month`, `Year`: calendar periods from midnight in UTC, or a cap's `.in_timezone(..)`, and a tier period's always in UTC; `Days(n)`: the last `n` days; `Lifetime` |
| `Tier::new(name, points)` | Reached by earning `points` over the tier period; `name`, `points`, `perks` are public |
| `.multiplier(f64)` | Multiplies what rules give, to a thousandth |
| `.perk(name)` | A perk, which `has_perk(name)` checks; a tier has only its own, not those below it |
| `trait HasPoints: Model` | `impl HasPoints for User {}` on any model, whatever its key: a `u64`, an `i64`, a `Uuid`, a `Ulid` or a `String` |

Boot fails with an `Error::Config` naming the `Rule::new(..)` or `Tier::new(..)` to fix: a rule
that gives 0 points or fewer, per an amount of 0 or less, with a cap of 0 or less, or in a time
zone the time zone database doesn't have; two tiers
of one name or one number of points, a tier below 0 points, or a multiplier of 0 or less. A
setting out of range fails it the same way.

## Points

| Item | Does |
| --- | --- |
| `Rewards::award(&owner, n)` | An `Earned` entry of exactly `n`, expiring after `REWARDS_EXPIRE_AFTER_DAYS`; `PointsEarned` |
| `Rewards::deduct(&owner, n)` | A `Spent` entry of `-n`; `PointsSpent`; `NotEnoughPoints` when they can spend fewer. An admin's correction down is a deduction too, told apart by its reason |
| `PendingPoints`: `.for_(reason)`, `.metadata(json)`, `.key(key)` | Then `.await` for the `LedgerEntry` |
| `Rewards::earn(&owner, rule)` | The rule's points, times the tier's multiplier and the earn's, rounded once, within its cap; `PointsEarned`. `UnknownRule`, `CapReached`, `WrongCurrency` |
| `PendingEarn`: `.spend(Money)`, `.multiplier(f64)`, `.metadata(json)`, `.key(key)` | Then `.await` for `Option<LedgerEntry>`: `None` when it earns 0. `.multiplier(2.0)` doubles the points, to a thousandth, on top of the tier's; the cap clamps the multiplied points as any, a key's retry returns the first entry whatever its multiplier, and a multiplier of 0 or less is `Invalid` |
| `Rewards::reverse(&owner, key)` | Takes back what `key` earned: a `Reversed` entry; `PointsReversed`. `NotEarned` for a key nothing earned with |
| `PendingReversal`: `.refund(Money)`, `.for_(reason)`, `.key(key)` | The refund's share of the spend, else all that's left; its key is `reverse:{key}` unless given, and `Invalid` if it took back another key's points. `.await` for `Option<LedgerEntry>`: `None` when nothing is left, and an entry of 0 for a refund too small for a point |
| `owner.points()` | `i64`: the balance less what has expired, `0` before any |
| `owner.points_history()` | `db::Builder<LedgerEntry>`, newest first |
| `owner.points_account()` | `Option<PointsAccount>`, `None` before it earns |
| `owner.tier()` | `Option<Tier>`, kept for `REWARDS_TIER_GRACE_DAYS` after points ageing out left it short, however late `rewards:tiers` runs; a reversal that takes it away drops it at once |
| `owner.has_perk(perk)` | `bool` |
| `account.owner::<M>()` | `Option<M>`: `None` for another model's account, or a deleted owner |

A key is unique to the account: a second call with one writes nothing and returns the first
call's entry, or redemption, and a key another kind of change used is `Invalid`. Spending
(`deduct`, `redeem`) writes off what has expired first, and takes the oldest points first. A
reversal of points already spent takes the balance below 0, or with `Reversal::UpToBalance`
takes what it can and writes `{"forgiven": n}` in the entry's metadata, which tiers count as
taken back. A refund of a `.points(n)` rule's entry, which had no spend, is `Error::Invalid`.

## Rewards and redemption

| Item | Does |
| --- | --- |
| `Reward::make(name, cost)` | A `PendingReward` in the current organization's catalog: a coupon, in unlimited stock |
| `.stock(n)`, `.coupon(Money)`, `.credit(Money)`, `.fulfilled_by(name)`, `.inactive()` | Then `.save()` or `.await` for the `Reward` |
| `reward.value()` | `Option<Money>`, for a coupon or credit given one |
| `Reward::catalog()` | `db::Builder<Reward>`: the current organization's active rewards |
| `Rewards::redeem(&owner, &reward)` | Holds the cost, takes one from stock and runs the fulfilment: `Redemption`. `RewardInactive`, `OutOfStock`, `NotEnoughPoints`; `ModelNotFound` for a deleted reward or another organization's |
| `PendingRedemption`: `.key(key)` | Then `.await` |
| `Rewards::fulfil(&redemption)` | Marks a held one fulfilled; `RewardRedeemed`. `AlreadyFulfilled`, `AlreadyReleased` |
| `Rewards::release(&redemption)` | A held one's points back, as a `Released` entry that expires afresh, and its stock. `AlreadyFulfilled`, `AlreadyReleased` |
| `Rewards::use_coupon(code)` | Marks the coupon used, once. `CouponUsed`, `UnknownCoupon` for none of the current organization's |
| `trait Fulfils` | `async fn fulfil(&self, &Redemption, &Reward) -> laravel::Result<Fulfilment>` |
| `Fulfilment` | `Done`, `Code(String)`: fulfilled with the code; `Later`: held until `Rewards::fulfil` |
| `Coupon` | The fulfilment `coupon`: `XXXX-XXXX` from `A`–`Z` and `2`–`9`, without `O` or `I` |
| `Credit` | The fulfilment `credit`: done at once, for a `RewardRedeemed` listener to credit `reward.value()` |

`redeem` runs in one locked transaction: the keyed check, the active reward of the owner's
organization (`Invalid` for a cost below 0, set on the model), the fulfilment's name (`Config`
for one the provider doesn't have), the stock (`stock > 0` in the update itself, so the last one
goes once), a held `Redemption`, and a `Redeemed` entry. The fulfilment runs after it commits;
`Done` and `Code` fulfil it and dispatch `RewardRedeemed`, `Later` returns it as it was before
the fulfilment ran (held, even if a sync-queue job fulfilled it since), and an error releases it
and returns the error.

## Models

Laravel Rust models, each `#[non_exhaustive]`: read them with `query()` and their columns.

| Model | Fields |
| --- | --- |
| `PointsAccount` | `id`, `owner_type` (the owner's table), `owner_id` (its key as text), `organization_id`, `balance` (the cached sum of the entries), `tier`, `tier_since`, `tier_grace_until`, `warned_until`, `created_at`, `updated_at` |
| `LedgerEntry` | `id`, `account_id`, `organization_id` (its account's), `kind`, `points` (signed), `balance` (after it), `reason`, `metadata` (a JSON object), `idempotency_key`, `expires_at`, `reverses` (the entry it takes back), `spend_amount` (minor units), `spend_currency`, `created_at`. Updating or deleting one is an error |
| `Reward` | `id`, `organization_id`, `name`, `cost`, `stock` (`None`: unlimited), `fulfilment` (`coupon`, `credit` or a name of yours), `value_amount`, `value_currency`, `active`, `created_at`, `updated_at` |
| `Redemption` | `id`, `account_id`, `organization_id` (its account's), `reward_id`, `points`, `status`, `code`, `fulfilled_at`, `released_at`, `used_at`, `created_at`, `updated_at` |

| Enum | Values, as `laravel::Enum` columns and JSON hold them |
| --- | --- |
| `EntryKind` | `earned` (the default), `spent`, `redeemed`, `released`, `expired`, `reversed` |
| `RedemptionStatus` | `held` (the default), `fulfilled`, `released` |

## Events

Each is `#[non_exhaustive]`, carries `account` (the `PointsAccount` after it), and is dispatched
inside the transaction that made it, to be heard once that commits.

| Event | Fields | When |
| --- | --- | --- |
| `PointsEarned` | `account`, `entry` | `award`, `earn` |
| `PointsSpent` | `account`, `entry` | `deduct` |
| `PointsExpired` | `account`, `entry` | `rewards:expire` wrote points off, or a spend did first |
| `PointsReversed` | `account`, `entry` | `reverse` |
| `PointsExpiringSoon` | `account`, `points`, `expires_at` | `rewards:expire`, once for the lots within `REWARDS_EXPIRY_WARNING_DAYS` |
| `TierChanged` | `account`, `from`, `to` (`Option<String>`) | A tier up or down |
| `RewardRedeemed` | `account`, `redemption`, `reward` | A redemption fulfilled, at once or by `Rewards::fulfil` |

## Mail

`.notify::<M>()` queues each to `M`'s `ReceivesMail` address once its event commits. An owner
that isn't an `M`, or has no address, gets none; a mail that can't be queued is reported.

| Mailable | Fields | Subject | View |
| --- | --- | --- | --- |
| `PointsExpiringMail` | `points`, `expires_on` (`January 1, 2027`) | `{points} of your points expire on {expires_on}` | `rewards::mail.points-expiring` |
| `TierChangedMail` | `from`, `to` | `Your rewards tier has changed` | `rewards::mail.tier-changed` |

Copy `resources/views/mail/points-expiring.html` or `tier-changed.html` to
`resources/views/vendor/rewards/mail/` to change one.

## Commands

| Command | Schedule | Does | Says |
| --- | --- | --- | --- |
| `rewards:expire` | Hourly | Writes `Expired` entries for what has expired, then dispatches `PointsExpiringSoon` | `Wrote off expired points on 3 accounts, and warned 2 of points expiring soon.` |
| `rewards:tiers` | Daily | Checks the tier of each account that has one | `Checked the tiers of 12 accounts.` |

Each account changes locked, in a transaction of its own, so both are safe on every server at
once.

## laravel-ticketing and laravel-invoices

| Event | Does | Key |
| --- | --- | --- |
| laravel-ticketing `OrderPaid` | Earns the rule on `total` less the order's refunds that aren't `Failed`, at least 0, for the `M` whose key is `user_id`, with `{"order": id, "refunds": [ids]}` | `ticketing_order:{order_id}` |
| laravel-ticketing `RefundIssued` | Takes back the refund's `amount` share of that, unless the order's `refunds` has it | `ticketing_refund:{refund_id}` |
| laravel-invoices `InvoicePaid` | Earns the rule on `total` less `credited`, for an invoice (not a credit note) whose `buyer_type` is `M`'s table, with `{"invoice": id}` | `invoice:{id}` |
| laravel-invoices `InvoiceCredited` | Takes back the credit note's `total` share of that | `credit_note:{id}` |

An invoice whose source is a `ticketing_orders` or `ticketing_refunds` row, and its credit
notes, earn and take back nothing, as `OrderPaid` and `RefundIssued` do it for the order. With
the `organization` feature, an invoice's points are in the program of its `organization_id`
(`0` for none), whichever organization is current, and an order's always outside any (`0`), as
orders carry none. An order without a user, or an owner that no longer exists, earns nothing. The package's refusals are logged (`CapReached` and `NotEarned` at
`debug`, the rest at `warn`) and the listener succeeds; any other error fails it, so the outbox
delivers the event again.

## Organizations

With the `organization` feature, every call reads `laravel_organization::Organization::current()`:
accounts, entries, the catalog and redemptions are per organization (`organization_id`), and
`redeem`, `use_coupon`, `fulfil` and `release` find only the current organization's rewards,
coupons and redemptions (`ModelNotFound` naming the `Reward` or `Redemption`, or `UnknownCoupon`,
for another's). Outside one it's `0`, as without the feature. `organization.execute(|| ..)` runs a
call in another. A queued job runs in one only with laravel-organization's `InOrganization`
middleware; `app.job(..)` runs it in none, and on the sync queue
`organization.execute(|| job.dispatch())` runs it in that one.

The four models are `#[belongs_to_organization]`: `PointsAccount::scoped()`,
`LedgerEntry::scoped()`, `Reward::scoped()` and `Redemption::scoped()` are the current
organization's, `Scoped<Redemption>` binds a route's, laravel-organization's guard refuses a query
of their tables without `organization_id`, its export and purge take their rows, and
`rls::enable` protects their tables. With row-level security, a call outside any organization is
refused, as for every protected table; `rewards:expire` and `rewards:tiers` read every
organization's accounts inside `rls::bypass` and write each one inside its organization, and the
integrations earn and take back inside `rls::bypass`, in the organization the order or invoice
names.

## Testing your app

`laravel_rewards::testing`, each `async`, panicking with what there was:

| Function | Passes when |
| --- | --- |
| `assert_awarded(&owner, n)` | An `Earned` entry of `n` points |
| `assert_awarded_for(&owner, reason)` | An `Earned` entry for `reason`, or by the rule named it |
| `assert_not_awarded(&owner)` | No `Earned` entry |
| `assert_balance(&owner, n)` | `owner.points()` is `n` |
| `assert_redeemed(&owner, &reward)` | A redemption of `reward` that wasn't released |

They read the database, so they hold under `laravel::event::fake()`, which stops the listeners
but not the ledger. They return `()`, and read the current organization's points: in another,
`acme.execute(|| async { assert_balance(&user, 400).await; Ok(()) })`. The package reads
`laravel::now()`, so `app.travel_to(..)` and `app.travel(..)` move caps, expiry and tiers.

## Errors

`laravel_rewards::Error`, `#[non_exhaustive]`; async calls return it inside `laravel::Error`.
`Error::from_laravel(&error)` gets it back, and `RewardsError`, on `laravel::Error`, checks each:
`error.is_not_enough_points()`, `is_cap_reached()`, `is_unknown_rule()`, `is_wrong_currency()`,
`is_out_of_stock()`, `is_reward_inactive()`, `is_already_fulfilled()`, `is_already_released()`,
`is_coupon_used()`, `is_unknown_coupon()`, `is_not_earned()`, `is_invalid()`, `is_config()`,
`is_money()`. `Display` is for the developer and says what to do in code; `message()` is for the
customer; `code()` is the check's name without `is_`.

| Variant | Status | `message()` |
| --- | --- | --- |
| `NotEnoughPoints { balance, needed }` | 422 | You have 120 points, and this needs 500. |
| `CapReached { rule, resets_at, timezone }` | 422 | You've earned all the points this gives until 2026-12-12 00:00 UTC. `resets_at` is the next calendar period's start, midnight in the rule's `timezone` (`UTC` unless `.in_timezone(..)` sets it), which the message shows the time in, or when a `Days(n)` cap's oldest points leave it; `None` for `Lifetime`, which says "You've earned all the points this gives." |
| `UnknownRule { rule }` | 500 | Rewards aren't set up right yet. |
| `WrongCurrency { rule, expected, given }` | 422 | This earns points in USD, not EUR. |
| `OutOfStock { reward }` | 409 | Free coffee is out of stock. |
| `RewardInactive { reward }` | 409 | Free coffee isn't available. |
| `AlreadyFulfilled { redemption }` | 409 | This reward was handed over already. |
| `AlreadyReleased { redemption }` | 409 | This redemption was cancelled already, and its points given back. |
| `CouponUsed { code }` | 409 | The coupon K7Q2-M9XA was used already. |
| `UnknownCoupon { code }` | 404 | There's no coupon K7Q2-M9XA. |
| `NotEarned { key }` | 422 | There are no points to take back for this. |
| `Invalid { message }` | 422 | That isn't something rewards can do. |
| `Config { setting, message }` | 500 | Rewards aren't set up right yet. |
| `Money(laravel_currency::Error)` | 422 | laravel-currency's own |

Returned from a handler with `?`, a request that expects JSON gets
`{"message": "You have 120 points, and this needs 500.", "error": "not_enough_points", "balance": 120, "needed": 500}`:
the plain message, the code, and the variant's fields. The developer's message is logged at
`debug`.

## Tables and settings

| Table | Columns |
| --- | --- |
| `rewards_accounts` | `id`, `owner_type`, `owner_id` (text), `organization_id` (default 0), `balance`, `tier`, `tier_since`, `tier_grace_until`, `warned_until`, timestamps; unique (`owner_type`, `owner_id`, `organization_id`) |
| `rewards_entries` | `id`, `account_id` (foreign key), `organization_id` (default 0), `kind`, `points`, `balance`, `reason`, `metadata` (JSON), `idempotency_key`, `expires_at` (indexed), `reverses`, `spend_amount`, `spend_currency`, `created_at`; unique (`account_id`, `idempotency_key`); index (`account_id`, `kind`) |
| `rewards_rewards` | `id`, `organization_id`, `name`, `cost`, `stock`, `fulfilment` (default `coupon`), `value_amount`, `value_currency`, `active` (default true), timestamps |
| `rewards_redemptions` | `id`, `account_id`, `organization_id` (default 0), `reward_id`, `points`, `status`, `code` (unique), `fulfilled_at`, `released_at`, `used_at`, timestamps |

| Setting | Default | Does |
| --- | --- | --- |
| `REWARDS_EXPIRE_AFTER_DAYS` | `365` | How long earned points last; `0` for never, at most 36,500 |
| `REWARDS_EXPIRY_WARNING_DAYS` | `14` | How long before they expire `PointsExpiringSoon` warns; `0` for never, at most 3,650 |
| `REWARDS_ROUNDING` | `down` | How a rule's points round: laravel-currency's modes, such as `half_up` or `half_even`; `unnecessary` is a `Config` error |
| `REWARDS_REVERSAL` | `allow_negative` | Or `up_to_balance`: what a reversal of spent points does |
| `REWARDS_TIER_GRACE_DAYS` | `30` | How long a tier lasts once points ageing out leave it short, counted from then; at most 3,650. None for a reversal |

In code, `config.section_mut::<RewardsConfig>()` has `expire_after_days`, `expiry_warning_days`,
`rounding` (`Rounding`), `reversal` (`Reversal::AllowNegative` or `UpToBalance`) and
`tier_grace_days`.

## Testing the crate

Builds go on the T9 drive: `export CARGO_TARGET_DIR=/Volumes/T9/tmp/laravel-rewards-target
TMPDIR=/Volumes/T9/tmp`, `-j2`.

- SQLite: `cargo test --all-features` (unit, `tests/ledger.rs`, `earning.rs`, `tiers.rs`,
  `redemption.rs`, `integrations.rs`, `organizations.rs`, `notifications.rs`, `testing.rs`,
  `distributed.rs`, and the doctests, README's included). `cargo test` runs them without the
  optional features.
- PostgreSQL: `docker run -d --rm --name lrw-pg -e POSTGRES_PASSWORD=password -e POSTGRES_DB=rewards -p 55826:5432 postgres:16-alpine`,
  then `TEST_DATABASE_URL=postgres://postgres:password@127.0.0.1:55826/rewards cargo test --all-features --features laravel/database-postgres --lib --tests`.
- MySQL: `docker run -d --rm --name lrw-mysql -e MYSQL_ROOT_PASSWORD=password -e MYSQL_DATABASE=rewards -p 33610:3306 mysql:8.4`,
  then the same with `TEST_DATABASE_URL=mysql://root:password@127.0.0.1:33610/rewards` and `laravel/database-mysql`.
- One container at a time. Each test creates a database of its own on the server, and drops it.
