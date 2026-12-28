# Changelog

## 0.5.0

Released on 2026-12-28, for Laravel Rust 0.7. For Laravel Rust 0.5, stay on 0.4. No public API of
this crate changed, and there is no migration.

- **Laravel Rust 0.7.0**: `laravel-rust` is `=0.7.0`, laravel-currency is 0.4, and the
  `organization`, `ticketing` and `invoices` features need laravel-organization 0.6,
  laravel-ticketing 0.5 and laravel-invoices 0.4 (they were 0.5, 0.4 and 0.3). Laravel Rust 0.6
  and 0.7 have changes of their own for an app: see its upgrade guide.

## 0.4.0

Released on 2026-12-23, for Laravel Rust 0.5. For Laravel Rust 0.4, stay on 0.3. No public API of
this crate changed, and there is no migration.

- **Laravel Rust 0.5.0**: `laravel-rust` is `=0.5.0`, laravel-currency is 0.3, and the
  `organization`, `ticketing` and `invoices` features need laravel-organization 0.5,
  laravel-ticketing 0.4 and laravel-invoices 0.3 (they were 0.4, 0.3 and 0.2).
- **Writes outside a transaction**: Laravel 0.5 runs a write again after a dropped connection, so
  one the database already committed can apply twice. Every ledger and balance write runs in the
  account's locked transaction, keyed by the entry's idempotency key. Three calls write outside
  one, and a repeat of each is harmless or reported: marking a redemption fulfilled or released
  and spending a coupon are conditional updates, so a repeat finds the change made and returns
  `AlreadyFulfilled`, `AlreadyReleased` or `CouponUsed` for a call that did succeed; the
  redemption is in the state asked for. `Reward::make(..).save()` inserts a catalog row with no
  unique index on its name, so a repeat adds a second reward of the same name, which an admin
  deletes or deactivates (adding the index would be a migration, left for a later minor).

## 0.3.0

Released on 2026-12-22.

Points for any model, whatever its key, and the rewards' tables under laravel-organization 0.4's
row-level security. Breaking: read Upgrading, below. One migration.

- `HasPoints` fits any model: a `u64`, an `i64`, a `Uuid`, a `Ulid` or a `String` key, as a
  family's kid without an account keyed by a UUID. `PointsAccount::owner_id` is the key as text,
  and `account.owner::<M>()` finds a UUID owner, and one that's a scoped model, too. `OwnerKey`
  is gone.
- The `organization` feature is for `laravel-organization` 0.4. `PointsAccount`, `LedgerEntry`,
  `Reward` and `Redemption` are its scoped models: `Redemption::scoped()` is the current
  organization's redemptions and `Scoped<Redemption>` binds a route's, its guard refuses a query
  of their tables without `organization_id`, its export has their rows and its purge deletes them,
  where a purge was stopped by the entries' foreign key, and `rls::enable(tx, "rewards_entries")`
  protects a table where it refused, as no scoped model had one.
- `LedgerEntry::organization_id` and `Redemption::organization_id`, their account's.
- With row-level security, the package works as a role that's neither a superuser nor
  `BYPASSRLS`, one organization's rows out of another's reach in the database too:
  `rewards:expire` and `rewards:tiers` read every organization's accounts inside `rls::bypass` and
  change each one inside its organization, where they failed with "No organization is set", and
  the integrations earn and take back inside `rls::bypass`, in the organization the order or
  invoice names.

### Upgrading

- `cargo run -- migrate`: `0001_01_04_000002_key_and_scope_rewards_tables` turns `owner_id` into
  text, `42` as it was, and adds `organization_id` to `rewards_entries` and
  `rewards_redemptions`, each row's its account's. It runs as the database's owner, as migrations
  do with row-level security.
- Code that compared `account.owner_id` with an integer compares it with the key's text:
  `PointsAccount::owner_id.eq(user.id.to_string())`. A bound on `OwnerKey` becomes `HasPoints`'
  own `Model`.
- With `organization`: a query of the rewards' tables of your own names `organization_id`, as
  `Redemption::scoped()` does, or runs inside `without_organization_scope`, or the guard refuses
  it. A `LedgerEntry::create()` or `Redemption::create()` of your own sets `organization_id`
  outside an organization. With row-level security, run `rls::enable` for the four tables in a
  migration of yours after the package's: with `require_row_level_security()` the server doesn't
  start until they're protected. A call outside any organization is then refused, as for every
  protected table, so run it inside `organization.execute(..)`, or `rls::bypass` for
  organization 0.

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
