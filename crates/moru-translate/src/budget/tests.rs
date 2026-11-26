use std::time::Duration;

use super::*;

#[tokio::test]
async fn reservations_hold_room_until_settled_or_dropped() {
    let budget = Budget::new(Some(1.0), 0.25);
    let first = budget.reserve(0.5).await.unwrap();
    assert_eq!(budget.in_flight(), 1);
    assert!((budget.reserved_usd() - 0.5).abs() < 1e-12);
    budget.settle(first, 0.1);
    assert!((budget.spent_usd() - 0.35).abs() < 1e-12);
    assert_eq!((budget.in_flight(), budget.reserved_usd()), (0, 0.0));
    // Dropped unsettled: released, nothing counted.
    drop(budget.reserve(0.6).await.unwrap());
    assert!((budget.spent_usd() - 0.35).abs() < 1e-12);
    assert_eq!(budget.in_flight(), 0);
    // Exactly filling the cap fits.
    let full = budget.reserve(0.65).await.unwrap();
    budget.settle(full, 0.65);
    assert!((budget.spent_usd() - 1.0).abs() < 1e-12);
}

#[tokio::test]
async fn a_call_that_does_not_fit_waits_for_the_ones_out() {
    let budget = Budget::new(Some(1.0), 0.0);
    let out = budget.reserve(0.7).await.unwrap();
    let waiting = {
        let budget = budget.clone();
        tokio::spawn(async move { budget.reserve(0.5).await.map(|r| r.usd()) })
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!waiting.is_finished(), "0.7 out, 0.5 more does not fit");
    // The call out cost less than it held: room for the waiting one.
    budget.settle(out, 0.2);
    assert_eq!(waiting.await.unwrap(), Ok(0.5));
}

#[tokio::test]
async fn with_nothing_out_a_call_that_does_not_fit_is_refused() {
    let budget = Budget::new(Some(1.0), 0.0);
    let out = budget.reserve(0.7).await.unwrap();
    let waiting = {
        let budget = budget.clone();
        tokio::spawn(async move { budget.reserve(0.5).await.map(|r| r.usd()) })
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    // It cost all it held: the waiting call can never fit.
    budget.settle(out, 0.7);
    assert_eq!(
        waiting.await.unwrap(),
        Err(OverBudget {
            cap_usd: 1.0,
            spent_usd: 0.7,
            needed_usd: 0.5
        })
    );
    assert!(budget.reserve(0.31).await.is_err());
    assert!(budget.reserve(0.3).await.is_ok());
}

#[tokio::test]
async fn free_calls_and_uncapped_budgets_never_wait() {
    let capped = Budget::new(Some(0.5), 0.6);
    let free = capped.reserve(0.0).await.unwrap();
    assert_eq!((free.usd(), capped.in_flight()), (0.0, 0));
    // A free route's turn still counts what it says it cost.
    capped.settle(free, 0.01);
    assert!((capped.spent_usd() - 0.61).abs() < 1e-12);
    let open = Budget::default();
    let call = open.reserve(1e9).await.unwrap();
    assert_eq!(call.usd(), 0.0);
    open.settle(call, 2.0);
    assert_eq!(open.spent_usd(), 2.0);
}

#[tokio::test]
async fn a_hold_counts_as_out_even_past_the_cap() {
    let budget = Budget::new(Some(1.0), 0.9);
    let held = budget.hold(0.5);
    assert_eq!(budget.in_flight(), 1);
    let waiting = {
        let budget = budget.clone();
        tokio::spawn(async move { budget.reserve(0.05).await.is_ok() })
    };
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert!(!waiting.is_finished());
    drop(held);
    assert!(waiting.await.unwrap());
}

#[tokio::test]
async fn a_round_holds_what_fits_in_order_and_the_rest_waits_counted() {
    let budget = Budget::new(Some(1.0), 0.25);
    // 0.75 of room: the first two fit, the third does not, nor what follows.
    let (sent, first) = budget.reserve_some(&[0.25, 0.5, 0.5, 0.125]).await.unwrap();
    assert_eq!((sent, first.usd(), budget.in_flight()), (2, 0.75, 1));
    let mut waits = budget.waits();
    assert!(!*waits.borrow_and_update());
    let rest = {
        let budget = budget.clone();
        tokio::spawn(async move {
            budget
                .reserve_some(&[0.5, 0.125])
                .await
                .map(|(sent, held)| (sent, held.usd()))
        })
    };
    // Nothing more fits while the first holds: the run shows the wait.
    waits.changed().await.unwrap();
    assert!(*waits.borrow_and_update());
    budget.settle(first, 0.125);
    assert_eq!(rest.await.unwrap(), Ok((2, 0.625)));
    assert!(!*waits.borrow());
    assert_eq!(budget.refused_usd(), None);
}

#[tokio::test]
async fn a_waiting_call_dropped_stops_counting_and_a_refusal_is_kept() {
    let budget = Budget::new(Some(1.0), 0.5);
    let out = budget.reserve(0.25).await.unwrap();
    let mut waits = budget.waits();
    let waiting = {
        let budget = budget.clone();
        tokio::spawn(async move { budget.reserve(0.5).await.is_ok() })
    };
    waits.changed().await.unwrap();
    assert!(*waits.borrow_and_update());
    // The run stopped while it waited.
    waiting.abort();
    assert!(waiting.await.unwrap_err().is_cancelled());
    assert!(!*waits.borrow());
    // With nothing out, a round whose first request cannot fit is refused,
    // and the next cap has to cover that request.
    budget.settle(out, 0.25);
    assert_eq!(
        budget
            .reserve_some(&[0.5, 0.125])
            .await
            .map(|(sent, _)| sent),
        Err(OverBudget {
            cap_usd: 1.0,
            spent_usd: 0.75,
            needed_usd: 0.5
        })
    );
    assert_eq!(budget.refused_usd(), Some(0.5));
    // Free requests always fit; a round with no cap holds nothing.
    let (sent, free) = budget.reserve_some(&[0.0, 0.0]).await.unwrap();
    assert_eq!((sent, free.usd(), budget.in_flight()), (2, 0.0, 0));
    let (sent, open) = Budget::default().reserve_some(&[1e9, 2.0]).await.unwrap();
    assert_eq!((sent, open.usd()), (2, 0.0));
}
