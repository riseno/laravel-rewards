//! Which tier an account stands in: up at once, down after the grace, or at once for a reversal.

use laravel::time::tz::TimeZone;
use laravel::time::{Dates, Timestamp, ToSpan};

use crate::rules::reversal::forgiven;
use crate::service_provider::Program;
use crate::{EntryKind, LedgerEntry, Period, PointsAccount, RewardsConfig, Tier, TierChanged};

/// Move the locked `account` to the tier its points earn, keeping a higher one through its
/// grace, and dispatch `TierChanged` when it moves. The ledger runs it after every award, and a
/// reversal with the points it just `taken` back.
pub(crate) async fn evaluate(account: &mut PointsAccount, taken: i64) -> laravel::Result<()> {
    let program = laravel::resolve::<Program>().await?;
    if program.tiers.is_empty() && account.tier.is_none() {
        return Ok(());
    }
    let (to, since, grace) = standing(account, &program, taken).await?;
    if (&to, since, grace) == (&account.tier, account.tier_since, account.tier_grace_until) {
        return Ok(());
    }

    PointsAccount::query()
        .filter(PointsAccount::id.eq(account.id))
        .update()
        .tier(to.clone())
        .tier_since(since)
        .tier_grace_until(grace)
        .await?;
    let from = std::mem::replace(&mut account.tier, to.clone());
    account.tier_since = since;
    account.tier_grace_until = grace;
    if from != to {
        TierChanged {
            account: account.clone(),
            from,
            to,
        }
        .dispatch()
        .await?;
    }
    Ok(())
}

/// The tier `account` stands in now, as [`evaluate`] would leave it: the account's own may be
/// one whose grace is over, until `rewards:tiers` drops it.
pub(crate) async fn tier<'a>(
    account: &PointsAccount,
    program: &'a Program,
) -> laravel::Result<Option<&'a Tier>> {
    if account.tier.is_none() {
        return Ok(None);
    }
    let (to, ..) = standing(account, program, 0).await?;
    Ok(to.and_then(|name| program.tier(&name)))
}

/// Where `account`'s points put it now, `taken` of them just taken back: its tier's name, since
/// when, and until when a grace keeps it.
async fn standing(
    account: &PointsAccount,
    program: &Program,
    taken: i64,
) -> laravel::Result<(Option<String>, Option<Timestamp>, Option<Timestamp>)> {
    let now = laravel::now().timestamp();
    let mut entries = LedgerEntry::query().filter(
        LedgerEntry::account_id.eq(account.id)
            & LedgerEntry::kind.is_in([EntryKind::Earned, EntryKind::Reversed]),
    );
    // Tier periods count on UTC's calendar...
    if let Some(start) = program.tier_period.start(now, &TimeZone::UTC) {
        entries = entries.filter(LedgerEntry::created_at.ge(start));
    }
    // What a reversal forgave was taken back too...
    let forgave: i64 = entries
        .clone()
        .filter(LedgerEntry::kind.eq(EntryKind::Reversed))
        .get()
        .await?
        .iter()
        .map(forgiven)
        .sum();
    let earned = entries.sum::<i64>("points").await?.unwrap_or(0) - forgave;

    let target = |earned: i64| {
        program
            .tiers
            .iter()
            .rev()
            .find(|tier| tier.points <= earned)
    };
    let current = account.tier.as_deref().and_then(|name| program.tier(name));
    let mut to = target(earned).map(|tier| tier.name.clone());
    // Down from a tier the program still has, even with the points just taken back: kept until
    // the grace ends, as points ageing out of the period are. One the reversal took away, or one
    // the program no longer has, is left at once...
    let down = current.filter(|current| {
        target(earned + taken).is_none_or(|target| target.points < current.points)
    });
    // ...and the grace runs from when the points fell short, however late this sees it.
    let grace = match (down, account.tier_grace_until) {
        (None, _) => None,
        (Some(_), Some(until)) => Some(until),
        (Some(tier), None) => {
            let short = fell_short(account, program.tier_period, tier.points, now).await?;
            let days = RewardsConfig::current().tier_grace_days;
            Some(short.unwrap_or(now).plus(days.days()))
        }
    }
    .filter(|until| *until > now);
    if grace.is_some() {
        to.clone_from(&account.tier);
    }
    let since = if to == account.tier {
        account.tier_since
    } else {
        to.as_ref().map(|_| now)
    };
    Ok((to, since, grace))
}

/// When `account`'s points last fell short of `points` by ageing out of `period`, or `None` when
/// they haven't earned it since the account reached its tier, as for a tier given by hand.
async fn fell_short(
    account: &PointsAccount,
    period: Period,
    points: i64,
    now: Timestamp,
) -> laravel::Result<Option<Timestamp>> {
    // The last window to earn it ends after the account reached its tier...
    let Some(from) = account
        .tier_since
        .and_then(|since| period.start(since, &TimeZone::UTC))
    else {
        return Ok(None);
    };
    let entries: Vec<(Timestamp, i64)> = LedgerEntry::query()
        .filter(
            LedgerEntry::account_id.eq(account.id)
                & LedgerEntry::kind.is_in([EntryKind::Earned, EntryKind::Reversed])
                & LedgerEntry::created_at.ge(from),
        )
        .oldest(LedgerEntry::created_at)
        .get()
        .await?
        .iter()
        .map(|entry| (entry.created_at, entry.points - forgiven(entry)))
        .collect();
    let mut totals = vec![0];
    for (_, points) in &entries {
        totals.push(totals[totals.len() - 1] + points);
    }
    let before = |at: Timestamp| totals[entries.partition_point(|(made, _)| *made < at)];
    Ok(entries.iter().rev().find_map(|(at, _)| {
        let (start, end) = period.last_window(*at, &TimeZone::UTC)?;
        (end <= now && before(end) - before(start) >= points).then_some(end)
    }))
}
