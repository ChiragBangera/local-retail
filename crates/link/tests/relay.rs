use std::time::Duration;

use iroh::EndpointAddr;
use retail_link::{Event, Invite, LiveBill, Net, Phone, Shop, check_relay};

#[tokio::test]
async fn local_only_never_uses_a_saved_relay() {
    let (shop, _) =
        Shop::start_counter_with_relay("Demo", true, None, Net::LocalOnly, Some("invalid"))
            .await
            .unwrap();
    assert!(shop.invite().await.addr.relay_urls().next().is_none());
    shop.close().await;
    for address in [
        "http://relay.example.org",
        "https://user@relay.example.org",
        "https://relay.example.org/path",
    ] {
        assert!(check_relay(address).await.is_err());
        assert!(
            Shop::start_counter_with_relay("Demo", true, None, Net::Internet, Some(address))
                .await
                .is_err()
        );
    }
}

// No real shop names, credentials, payments or customer records leave this test.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires public iroh relays"]
async fn a_custom_relay_carries_an_existing_pairing_without_local_hints() {
    tokio::time::timeout(Duration::from_secs(95), async {
        // Select a reachable test relay dynamically, rather than pinning a provider URL.
        let (auto, _events) = Shop::start_counter("Demo", true, None, Net::Internet)
            .await
            .unwrap();
        let relay = loop {
            if let Some(url) = auto.invite().await.addr.relay_urls().next() {
                break url.clone();
            }
        };
        auto.close().await;
        let custom = relay.to_string();
        check_relay(&custom).await.unwrap();

        let (local, mut events) = Shop::start_counter("Demo", true, None, Net::LocalOnly)
            .await
            .unwrap();
        let phone = Phone::connect(&local.invite().await, "Owner", Net::LocalOnly)
            .await
            .unwrap();
        let Some(Event::Check { key, .. }) = events.recv().await else {
            panic!()
        };
        local.remember(key);
        let keys = local.keys(key).unwrap();
        let mut saved = phone.pairing().unwrap();
        let mut old = Invite::from_text(std::str::from_utf8(&saved[32..]).unwrap()).unwrap();
        old.addr = EndpointAddr::new(old.addr.id);
        saved.truncate(32);
        saved.extend_from_slice(old.to_text().as_bytes());
        phone.close().await;
        local.close().await;
        drop(local);

        let (shop, mut events) =
            Shop::start_counter_with_relay("Demo", true, Some(keys), Net::Internet, Some(&custom))
                .await
                .unwrap();
        let invite = loop {
            let invite = shop.invite().await;
            if invite.addr.relay_urls().next().is_some() {
                break invite;
            }
        };
        let decoded = Invite::from_text(&invite.to_text()).unwrap();
        assert_eq!(decoded.addr.relay_urls().collect::<Vec<_>>(), vec![&relay]);
        let phone = Phone::reconnect(&saved, "Owner").await.unwrap();
        assert!(matches!(events.recv().await, Some(Event::Connected { .. })));
        let bill = LiveBill {
            state: "Held".into(),
            items: "3".into(),
            ..Default::default()
        };
        shop.publish(bill.clone());
        assert_eq!(phone.next_bill().await.unwrap(), bill);
        phone.close().await;
        assert!(matches!(events.recv().await, Some(Event::Gone { .. })));

        // A phone paired over the internet may still have its former relay cached.
        old.addr = old
            .addr
            .with_relay_url("https://no-relay.invalid".parse().unwrap());
        saved.truncate(32);
        saved.extend_from_slice(old.to_text().as_bytes());
        let phone = Phone::reconnect(&saved, "Owner").await.unwrap();
        assert!(matches!(events.recv().await, Some(Event::Connected { .. })));
        shop.publish(bill.clone());
        assert_eq!(phone.next_bill().await.unwrap(), bill);
        phone.close().await;
        shop.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
#[ignore = "starts a real endpoint and attempts DNS resolution"]
async fn failed_check_cannot_succeed_through_the_public_pool() {
    assert!(check_relay("https://no-relay.invalid").await.is_err());
}
