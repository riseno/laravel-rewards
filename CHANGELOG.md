# Changelog

## 0.2.0

Laravel Rust 0.4.0 support. 0.1 is for laravel-rust 0.3.

- Built on `laravel-rust =0.4.0`, `laravel-currency` 0.2, and, behind their features,
  `laravel-organization` 0.3, `laravel-ticketing` 0.3 and `laravel-invoices` 0.2.
- Nothing forced: the public API is unchanged and no code needed a fix to build.
- The account lock's write-first update stays, as the row lock on PostgreSQL and MySQL; its comment
  no longer gives SQLite as the reason, whose transactions now begin immediately.
- Every `insert_or_ignore` checked (one, the account row): its values are the model's table name,
  integers and a timestamp, none of which MySQL cuts or SQLite skips as null.

## 0.1.0

The first version: loyalty points for Laravel Rust 0.3, on SQLite, PostgreSQL and MySQL. The
[README](README.md) shows each part and [docs/api.md](docs/api.md) lists every item.

- An append-only ledger per owner (`HasPoints`): `Rewards::award` and `deduct`, idempotency keys,
  each for one kind of change, and a cached balance that each change moves under the account's
  lock.
- Earning rules with `.points(n)`, `.per(amount, n)` and caps per `Period`, rounded by
  `REWARDS_ROUNDING`; a reached cap says when it gives again. `.multiplier(f64)` on an earn
  stacks with the tier's, within the cap.
- Caps counted on the shop's own day: `.cap(10, Period::Day).in_timezone("America/New_York")`
  starts the cap's days, weeks, months and years at midnight there, clock changes included.
- Points that expire oldest first after `REWARDS_EXPIRE_AFTER_DAYS`, with the hourly
  `rewards:expire` writing them off and warning `REWARDS_EXPIRY_WARNING_DAYS` before.
- `Rewards::reverse` with `.refund(amount)` shares that add up to every point however small each
  refund is, below zero or `up_to_balance` as `REWARDS_REVERSAL` says.
- Tiers with multipliers and perks over a tier period, a grace of `REWARDS_TIER_GRACE_DAYS` for
  points ageing out of it but none for a reversal, and the daily `rewards:tiers`.
- A rewards catalog with stock that never oversells, coupons, credit and fulfilments of the
  application's own, held, fulfilled or released.
- Seven events dispatched on commit, and `.notify::<M>()` mail for expiring points and tier changes.
- Features `organization` (a program per laravel-organization organization), `ticketing` and
  `invoices` (paid orders and invoices earn, refunds and credit notes take back): an order earns
  on what its refunds by then left, outside any organization whichever is current, an invoice in
  its own organization, and an invoice laravel-ticketing made from an order nothing, as the order
  earns.
- `laravel_rewards::testing` assertions, and errors with a status, a customer message and a JSON
  body.
