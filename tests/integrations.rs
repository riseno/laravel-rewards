//! The integrations: laravel-ticketing's paid orders and laravel-invoices' paid invoices earn
//! once, however often they're heard and on whichever server, and their refunds and credit notes
//! take back their share once.

#![cfg(all(feature = "ticketing", feature = "invoices"))]

mod common;

use common::{Cluster, User, application, cluster_with, user};
use laravel::event;
use laravel_invoices::{
    HasInvoices, IntoBuyer, Invoice, InvoiceCredited, InvoicePaid, InvoicesServiceProvider, Line,
    Party,
};
use laravel_rewards::prelude::*;
use laravel_ticketing::{
    FakeGateway, HasTickets, OrderPaid, Refund, RefundIssued, RefundStatus,
    TicketingServiceProvider,
};
use serde_json::json;
use tokio::sync::Mutex;

/// Ten servers hold up to 40 connections and PostgreSQL allows 100 clients, so the races take
/// turns.
static RACES: Mutex<()> = Mutex::const_new(());

impl HasInvoices for User {}
impl HasTickets for User {}

fn usd(amount: &str) -> Money {
    Money::of(amount, "USD").unwrap()
}

/// `n` servers that sell tickets with the fake gateway, give 1 point a dollar of each paid order
/// and invoice, and sell as Studio Nord.
async fn shop(n: usize) -> Cluster {
    let cluster = cluster_with(n, |url, _| {
        application(url)
            .with_envs([
                ("INVOICES_SELLER_NAME", "Studio Nord GmbH"),
                ("INVOICES_SELLER_ADDRESS", "Lindenstraße 12"),
                ("INVOICES_SELLER_POSTCODE", "10115"),
                ("INVOICES_SELLER_CITY", "Berlin"),
                ("INVOICES_SELLER_COUNTRY", "DE"),
                ("INVOICES_SELLER_TAX_ID", "DE123456789"),
                ("INVOICES_SELLER_EMAIL", "billing@studio-nord.example"),
            ])
            .with_providers(|providers| {
                providers.add(TicketingServiceProvider::new());
                providers.add(InvoicesServiceProvider::new());
                providers.add(
                    RewardsServiceProvider::new()
                        .rule(Rule::new("purchase").per(usd("1.00"), 1))
                        .ticketing::<User>("purchase")
                        .invoices::<User>("purchase"),
                );
            })
    })
    .await;
    cluster.travel_to("2026-12-11T09:30:00Z");
    cluster
}

/// The `OrderPaid` laravel-ticketing's outbox delivers for order `order` of `total`, by `user`.
fn order_paid(order: i64, user: Option<u64>, total: &str) -> OrderPaid {
    serde_json::from_value(json!({
        "id": format!("evt-order-{order}"),
        "order_id": order,
        "user_id": user,
        "subtotal": usd(total),
        "discount": usd("0.00"),
        "tax": usd("0.00"),
        "fees": usd("0.00"),
        "total": usd(total),
        "late": false,
    }))
    .unwrap()
}

/// The `RefundIssued` laravel-ticketing's outbox delivers for refund `refund` of `amount` of
/// order `order`, by `user`.
fn refund_issued(refund: i64, order: i64, user: Option<u64>, amount: &str) -> RefundIssued {
    serde_json::from_value(json!({
        "id": format!("evt-refund-{refund}"),
        "refund_id": refund,
        "order_id": order,
        "user_id": user,
        "amount": usd(amount),
        "tax": usd("0.00"),
        "fees": usd("0.00"),
        "ticket_ids": [],
        "reason": "requested_by_customer",
    }))
    .unwrap()
}

/// An invoice to `buyer` for three tickets at $40, issued.
async fn tickets(buyer: impl IntoBuyer) -> Invoice {
    Invoice::make()
        .buyer(buyer)
        .line(Line::new("Ticket", usd("40.00")).quantity(3))
        .issue()
        .await
        .unwrap()
}

/// Acme, organization 5, as a request that identified it holds it.
#[cfg(feature = "organization")]
fn acme() -> laravel_organization::Organization {
    serde_json::from_value(json!({
        "id": 5, "owner_id": 1, "name": "Acme", "slug": "acme", "personal": false,
        "settings": {}, "deleted_at": null, "suspended_at": null,
        "created_at": "2026-12-11T09:30:00Z", "updated_at": "2026-12-11T09:30:00Z",
    }))
    .unwrap()
}

/// Each account's organization and balance, by organization.
#[cfg(feature = "organization")]
async fn accounts() -> Vec<(i64, i64)> {
    PointsAccount::query()
        .order_by(PointsAccount::organization_id)
        .get()
        .await
        .unwrap()
        .into_iter()
        .map(|account| (account.organization_id, account.balance))
        .collect()
}

/// Each of `owner`'s entries as its points and its key, such as `25 ticketing_order:1`, sorted.
async fn moved(owner: &User) -> Vec<String> {
    let mut moved: Vec<String> = owner
        .points_history()
        .get()
        .await
        .unwrap()
        .into_iter()
        .map(|entry| format!("{} {}", entry.points, entry.idempotency_key.unwrap()))
        .collect();
    moved.sort();
    moved
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_servers_hearing_each_order_and_refund_again_earn_and_take_back_once() {
    let _turn = RACES.lock().await;
    let cluster = shop(10).await;
    let taylor = cluster.on(0, async || user("Taylor").await).await;
    let id = taylor.id;
    // Two orders of $25, each heard ten times, as the outbox delivers at least once...
    let earned = cluster
        .race(20, |i| {
            let order = (1 + i % 2) as i64;
            Box::pin(async move { event::dispatch(order_paid(order, Some(id), "25.00")).await })
        })
        .await;
    // ...then four refunds of $5 of the first, each heard five times.
    let taken = cluster
        .race(20, |i| {
            let refund = (i % 4) as i64;
            Box::pin(
                async move { event::dispatch(refund_issued(refund, 1, Some(id), "5.00")).await },
            )
        })
        .await;
    for result in earned.into_iter().chain(taken) {
        result.unwrap();
    }
    cluster
        .on(3, async || {
            assert_eq!(
                moved(&taylor).await,
                [
                    "-5 ticketing_refund:0",
                    "-5 ticketing_refund:1",
                    "-5 ticketing_refund:2",
                    "-5 ticketing_refund:3",
                    "25 ticketing_order:1",
                    "25 ticketing_order:2",
                ]
            );
            assert_eq!(taylor.points().await.unwrap(), 30);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_servers_hearing_each_invoice_and_credit_note_again_earn_and_take_back_once() {
    let _turn = RACES.lock().await;
    let cluster = shop(10).await;
    // An invoice paid and one of its three tickets credited, with the events caught to be heard
    // again on every server...
    let (taylor, paid, credited) = cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            let events = event::fake();
            let invoice = tickets(&taylor).await.mark_paid().await.unwrap();
            let line = &invoice.lines().get().await.unwrap()[0];
            invoice.credit().quantity(line, 1).await.unwrap();
            let paid = InvoicePaid::clone(&events.dispatched::<InvoicePaid>()[0]);
            let credited = InvoiceCredited::clone(&events.dispatched::<InvoiceCredited>()[0]);
            (taylor, paid, credited)
        })
        .await;
    let earned = cluster
        .race(10, |_| {
            let paid = paid.clone();
            Box::pin(async move { event::dispatch(paid).await })
        })
        .await;
    let taken = cluster
        .race(10, |_| {
            let credited = credited.clone();
            Box::pin(async move { event::dispatch(credited).await })
        })
        .await;
    for result in earned.into_iter().chain(taken) {
        result.unwrap();
    }
    cluster
        .on(3, async || {
            assert_eq!(
                moved(&taylor).await,
                [
                    format!("-40 credit_note:{}", credited.credit_note.id),
                    format!("120 invoice:{}", paid.invoice.id),
                ]
            );
            // A credit note is marked paid once its money has gone back, which earns nothing...
            credited.credit_note.mark_paid().await.unwrap();
            assert_eq!(taylor.points().await.unwrap(), 80);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_order_heard_after_its_refund_earns_on_what_it_kept() {
    let cluster = shop(1).await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            let concert = laravel_ticketing::Event::create()
                .name("Rust Fest")
                .await
                .unwrap();
            let ga = concert
                .ticket_types()
                .create()
                .name("General admission")
                .capacity(10)
                .price(usd("40.00"))
                .await
                .unwrap();
            let hold = ga.hold(3).for_user(&taylor).await.unwrap();
            let checkout = hold.checkout().await.unwrap();
            let gateway = laravel::resolve::<FakeGateway>().await.unwrap();
            gateway.pay(&checkout.session_id).await.unwrap();
            let order = checkout.order;
            let refund = order.refund().amount(usd("40.00")).await.unwrap();
            // ...and another the gateway couldn't pay back, so the money stayed with the shop.
            let failed = order.refund().amount(usd("40.00")).await.unwrap();
            Refund::query()
                .filter(Refund::id.eq(failed.id))
                .update()
                .status(RefundStatus::Failed)
                .await
                .unwrap();
            // The outbox delivers in no order: the refund first, which has nothing to take back
            // yet, then the order, then both refunds again, which the order already left out...
            let issued = refund_issued(refund.id, order.id, Some(taylor.id), "40.00");
            event::dispatch(issued.clone()).await.unwrap();
            event::dispatch(order_paid(order.id, Some(taylor.id), "120.00"))
                .await
                .unwrap();
            let kept = [format!("80 ticketing_order:{}", order.id)];
            assert_eq!(moved(&taylor).await, kept);
            event::dispatch(issued).await.unwrap();
            event::dispatch(refund_issued(failed.id, order.id, Some(taylor.id), "40.00"))
                .await
                .unwrap();
            assert_eq!(moved(&taylor).await, kept);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invoice_of_a_ticketing_order_leaves_the_order_to_earn_and_take_back() {
    let cluster = shop(1).await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            let events = event::fake();
            let invoice = tickets(&taylor).await.mark_paid().await.unwrap();
            let line = &invoice.lines().get().await.unwrap()[0];
            invoice.credit().quantity(line, 1).await.unwrap();
            let mut paid = InvoicePaid::clone(&events.dispatched::<InvoicePaid>()[0]);
            let mut credited = InvoiceCredited::clone(&events.dispatched::<InvoiceCredited>()[0]);
            drop(events);
            // As laravel-invoices' `Invoice::for_order` and `credit_refund` make them, of order 7
            // and its refund 9...
            for invoice in [&mut paid.invoice, &mut credited.invoice] {
                invoice.source_type = Some("ticketing_orders".into());
                invoice.source_id = Some(7);
            }
            credited.credit_note.source_type = Some("ticketing_refunds".into());
            credited.credit_note.source_id = Some(9);
            event::dispatch(paid).await.unwrap();
            assert!(moved(&taylor).await.is_empty());
            event::dispatch(order_paid(7, Some(taylor.id), "120.00"))
                .await
                .unwrap();
            event::dispatch(credited).await.unwrap();
            event::dispatch(refund_issued(9, 7, Some(taylor.id), "40.00"))
                .await
                .unwrap();
            assert_eq!(
                moved(&taylor).await,
                ["-40 ticketing_refund:9", "120 ticketing_order:7"]
            );
        })
        .await;
}

#[cfg(feature = "organization")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_invoice_earns_in_its_organization_whichever_is_current() {
    use laravel_organization::Organization;

    let cluster = shop(1).await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            let events = event::fake();
            let invoice = Invoice::make()
                .organization(5)
                .buyer(&taylor)
                .line(Line::new("Ticket", usd("40.00")).quantity(3))
                .issue()
                .await
                .unwrap()
                .mark_paid()
                .await
                .unwrap();
            let line = &invoice.lines().get().await.unwrap()[0];
            invoice.credit().quantity(line, 1).await.unwrap();
            tickets(&taylor).await.mark_paid().await.unwrap();
            let paid = events.dispatched::<InvoicePaid>();
            let (paid, mut ticketed) = (InvoicePaid::clone(&paid[0]), InvoicePaid::clone(&paid[1]));
            let credited = InvoiceCredited::clone(&events.dispatched::<InvoiceCredited>()[0]);
            drop(events);
            ticketed.invoice.source_type = Some("ticketing_orders".into());
            ticketed.invoice.source_id = Some(7);
            // Acme's invoice paid and credited from a webhook, in no organization, and the
            // invoice of ticketing order 7 marked paid in Acme, as the outbox earns the order in
            // none...
            event::dispatch(paid).await.unwrap();
            event::dispatch(credited).await.unwrap();
            acme().make_current();
            event::dispatch(ticketed).await.unwrap();
            Organization::forget_current();
            event::dispatch(order_paid(7, Some(taylor.id), "120.00"))
                .await
                .unwrap();
            assert_eq!(accounts().await, [(0, 120), (5, 80)]);
        })
        .await;
}

#[cfg(feature = "organization")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_order_and_its_refund_land_outside_any_organization_whichever_is_current() {
    let cluster = shop(2).await;
    let taylor = cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            // The outbox publishes in a request that identified Acme...
            acme().make_current();
            event::dispatch(order_paid(1, Some(taylor.id), "100.00"))
                .await
                .unwrap();
            event::dispatch(refund_issued(1, 1, Some(taylor.id), "30.00"))
                .await
                .unwrap();
            assert_eq!(taylor.points().await.unwrap(), 0);
            taylor
        })
        .await;

    cluster
        .on(1, async || {
            assert_eq!(
                moved(&taylor).await,
                ["-30 ticketing_refund:1", "100 ticketing_order:1"]
            );
            assert_eq!(accounts().await, [(0, 70)]);
        })
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_order_or_invoice_that_isnt_an_existing_users_earns_nothing() {
    let cluster = shop(1).await;
    cluster
        .on(0, async || {
            let taylor = user("Taylor").await;
            let gone = user("Gone").await;
            let gone_id = gone.id;
            gone.delete().await.unwrap();
            // A guest's order, an order of a user since deleted, a refund of an order that
            // earned nothing, and an invoice to a company...
            event::dispatch(order_paid(1, None, "25.00")).await.unwrap();
            event::dispatch(order_paid(2, Some(gone_id), "25.00"))
                .await
                .unwrap();
            event::dispatch(refund_issued(1, 3, Some(taylor.id), "5.00"))
                .await
                .unwrap();
            tickets(Party::new("Acme SARL"))
                .await
                .mark_paid()
                .await
                .unwrap();
            assert_eq!(LedgerEntry::query().count().await.unwrap(), 0);
            assert_eq!(PointsAccount::query().count().await.unwrap(), 0);
        })
        .await;
}
