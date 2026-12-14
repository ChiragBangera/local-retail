//! A stand-in for the shop PC in a terminal, for trying the phone app without the PC app:
//! prints the code for the phone, then asks the phone a question each time Enter is pressed.
//!
//!     cargo run -p retail_link --example shop            # same Wi-Fi only
//!     cargo run -p retail_link --example shop -- --internet

use std::io::BufRead;

use retail_link::{Event, Net, Shop};

#[tokio::main]
async fn main() {
    let net = if std::env::args().any(|a| a == "--internet") { Net::Internet } else { Net::LocalOnly };
    let (shop, mut events) = Shop::start("Test shop PC", net, false).await.expect("the link starts");
    let code = shop.invite().await.to_text();
    println!("Phone link code: {code}");
    println!("Type or paste it into the phone app, then press Enter here to ask the phone a question.");
    tokio::spawn(async move {
        while let Some(e) = events.recv().await {
            match e {
                Event::Pinged { .. } => {}
                e => println!("{e:?}"),
            }
        }
    });
    let (tx, mut enter) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            if line.is_err() || tx.send(()).is_err() {
                break;
            }
        }
    });
    let mut bill = 1001;
    while enter.recv().await.is_some() {
        match shop.ask("₹100 off", &format!("Bill {bill} · link test")).await {
            Ok(a) => println!("{} on {} after {:.1} s ({})", if a.approved { "Approved" } else { "Refused" }, a.phone, a.took.as_secs_f64(), a.route.words()),
            Err(e) => println!("{e}"),
        }
        bill += 1;
    }
    shop.close().await;
}
