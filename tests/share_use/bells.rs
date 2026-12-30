//! What is still there when an open window is about to ring (Decision 017, "The bell"): said by
//! the records of two real inboxes, without the relay.

use agent_inbox::share::bell::{arrival, Arrival};

use super::*;

/// What this look brought for the bell.
fn came(of: &mut Party) -> Vec<Arrival> {
    let news = Channel::link_news(&mut of.agent);
    news.iter().filter_map(arrival).collect()
}

async fn still(of: &mut Party, came: &[Arrival]) -> bool {
    let calls = of.tap.calls().len();
    let done = act(of, Act::Still(came.to_vec())).await;
    assert_eq!(of.tap.calls().len(), calls, "it asked the relay");
    let Done::Still(still) = done else { panic!() };
    still
}

#[tokio::test(flavor = "multi_thread")]
async fn what_came_is_looked_at_once_more() {
    let mut sam = party("bell", "sam").await;
    let mut ana = party("bell", "ana").await;
    let link = share(&sam, "payments-api", "ana").await;
    let id = use_link(&mut ana, &link).await.unwrap();
    look(&mut sam).await;
    let used = came(&mut sam);
    assert!(matches!(used[..], [Arrival::Used { .. }]), "{used:?}");
    assert!(still(&mut sam, &used).await);
    // The digits are typed: nothing waits for them, and the connection counts by itself.
    digits(&mut sam, "payments-api", &ana, &id).await;
    assert!(!still(&mut sam, &used).await);

    let (mut of_sam, mut of_ana) = (came(&mut sam), Vec::new());
    for _ in 0..2 {
        look(&mut ana).await;
        of_ana.extend(came(&mut ana));
        look(&mut sam).await;
        of_sam.extend(came(&mut sam));
    }
    // The first question came with the connection. Another one comes by itself.
    answers::ask(&ana, &id, "Is there a limit?").await;
    ana.agent.send_for_shares().await.unwrap();
    look(&mut sam).await;
    of_sam.extend(came(&mut sam));
    let joined = |a: &&Arrival| matches!(a, Arrival::Joined { .. });
    assert_eq!(of_ana.iter().filter(joined).count(), 1, "{of_ana:?}");
    let asked: Vec<Arrival> = of_sam
        .iter()
        .filter(|a| matches!(a, Arrival::Asked(_)))
        .cloned()
        .collect();
    assert!(of_sam
        .iter()
        .any(|a| matches!(a, Arrival::Connected { .. })));
    for one in of_sam.iter().filter(|a| !matches!(a, Arrival::Used { .. })) {
        assert!(still(&mut sam, std::slice::from_ref(one)).await, "{one:?}");
    }
    assert!(still(&mut ana, &of_ana).await);
    // The first is over and another is not: that one still counts.
    let both = [used.clone(), of_sam.clone()].concat();
    assert!(still(&mut sam, &both).await);

    assert_eq!(asked.len(), 1, "{of_sam:?}");
    // One that is settled by now doesn't count for the others that wait.
    let Arrival::Asked(mut gone) = asked[0].clone() else {
        panic!()
    };
    gone.question = "settled".into();
    assert!(!still(&mut sam, &[Arrival::Asked(gone)]).await);
    let stop = Act::Stop {
        project: "payments-api".into(),
        whom: None,
    };
    act(&mut sam, stop).await;
    assert!(!still(&mut sam, &both).await && !still(&mut sam, &asked).await);
    assert!(ana.agent.leave_link(&id).await.unwrap());
    assert!(!still(&mut ana, &of_ana).await);
    assert!(!still(&mut ana, &[]).await);
}
