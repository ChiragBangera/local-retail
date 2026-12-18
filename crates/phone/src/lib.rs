//! The owner's phone app's Rust core (PRD §24 Phase 5): the link to the shop PC, given to the
//! Kotlin app through UniFFI. The protocol and its encryption live in `retail_link`, shared
//! with the PC, so the two never drift apart; this crate only turns it into calls Kotlin can
//! make. Everything runs on one tokio runtime of its own, and Kotlin awaits the results as
//! suspend functions, so the phone's screen never waits for the network.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use retail_link::{IncomingAsk, Invite, LinkError, Net, Phone};
use tokio::runtime::Runtime;

uniffi::setup_scaffolding!();

fn runtime() -> &'static Runtime {
    static RT: OnceLock<Runtime> = OnceLock::new();
    RT.get_or_init(|| tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("the link's runtime starts"))
}

/// Runs `work` on the link's runtime and waits for it, from whichever thread Kotlin awaits on.
async fn on_runtime<T: Send + 'static>(work: impl Future<Output = T> + Send + 'static) -> Result<T, PhoneError> {
    runtime().spawn(work).await.map_err(|e| PhoneError::Link(e.to_string()))
}

/// What went wrong, in words for the owner (Kotlin gets the words as the exception's message).
#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum PhoneError {
    #[error("{0}")]
    Link(String),
}

impl From<LinkError> for PhoneError {
    fn from(e: LinkError) -> Self {
        PhoneError::Link(e.to_string())
    }
}

/// What a scanned code says before the phone connects.
#[derive(Debug, uniffi::Record)]
pub struct InviteInfo {
    pub shop: String,
}

/// Reads a scanned code: a shop PC's invitation, or an error saying it is not one.
#[uniffi::export]
pub fn read_invite(text: String) -> Result<InviteInfo, PhoneError> {
    Ok(InviteInfo { shop: Invite::from_text(&text)?.shop })
}

/// How a message to the shop PC went.
#[derive(Debug, uniffi::Record)]
pub struct PingResult {
    /// From sending to the reply, in milliseconds.
    pub took_ms: u64,
    /// The connection's own round-trip estimate, when it has one.
    pub network_ms: Option<u64>,
    pub path: Path,
}

/// A question from the counter for the owner: `title` is shown large ("₹100 off"), `detail`
/// says what it is about ("Bill 1001").
#[derive(Debug, uniffi::Record)]
pub struct Question {
    pub id: u64,
    pub title: String,
    pub detail: String,
}

/// How messages travel between the phone and the shop PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Path {
    /// Directly, on the same Wi-Fi.
    SameWifi,
    /// Directly, over the internet.
    Internet,
    /// Through the relay.
    Relay,
    /// Still finding the way.
    Finding,
}

impl From<retail_link::Route> for Path {
    fn from(r: retail_link::Route) -> Self {
        match r {
            retail_link::Route::SameNetwork => Path::SameWifi,
            retail_link::Route::Direct => Path::Internet,
            retail_link::Route::Relay => Path::Relay,
            retail_link::Route::Finding => Path::Finding,
        }
    }
}

#[derive(uniffi::Record)]
pub struct CounterLine {
    pub selling: String,
    pub floor: String,
    pub margin: String,
    pub below: bool,
    pub service: bool,
    pub name: String,
    pub detail: String,
    pub qty: String,
    pub price: String,
    pub discount: String,
    pub amount: String,
    pub note: String,
}

#[derive(uniffi::Record)]
pub struct SummaryRow {
    pub label: String,
    pub amount: String,
}

#[derive(uniffi::Record)]
pub struct CounterBill {
    pub review: Option<BillReview>,
    pub held: i32,
    pub margin: String,
    pub state: String,
    pub cashier: String,
    pub customer: String,
    pub items: String,
    pub total: String,
    pub lines: Vec<CounterLine>,
    pub summary: Vec<SummaryRow>,
}

#[derive(uniffi::Record)]
pub struct BillReview {
    pub alert_id: String,
    pub version: String,
    pub alerts: Vec<String>,
    pub discounts: Vec<String>,
}

#[derive(uniffi::Record)]
pub struct BillTicket {
    pub key: String,
    pub held: bool,
    pub title: String,
    pub subtitle: String,
    pub total: String,
}

#[derive(uniffi::Record)]
pub struct DayBills {
    pub tickets: Vec<BillTicket>,
    pub bill: Option<CounterBill>,
    pub history: bool,
    pub older: Option<String>,
    pub reason: String,
}

impl From<retail_link::LiveBill> for CounterBill {
    fn from(b: retail_link::LiveBill) -> Self {
        Self {
            review: b.review.map(|r| BillReview { alert_id: r.alert_id, version: r.version, alerts: r.alerts, discounts: r.discounts }),
            state: b.state,
            cashier: b.cashier,
            held: b.held,
            margin: b.margin,
            customer: b.customer,
            items: b.items,
            total: b.total,
            lines: b.lines.into_iter().map(|l| CounterLine {
                selling: l.selling, floor: l.floor, margin: l.margin, below: l.below, service: l.service,
                name: l.name, detail: l.detail, qty: l.qty, price: l.price,
                discount: l.discount, amount: l.amount, note: l.note,
            }).collect(),
            summary: b.summary.into_iter().map(|(label, amount)| SummaryRow { label, amount }).collect(),
        }
    }
}

/// The phone's connection to one shop PC.
#[derive(uniffi::Object)]
pub struct ShopLink {
    phone: Arc<Phone>,
    waiting: Mutex<HashMap<u64, IncomingAsk>>,
}

#[uniffi::export]
impl ShopLink {
    /// Connects with a scanned invitation; `phone_name` is how the PC names this phone.
    #[uniffi::constructor]
    pub async fn connect(invite: String, phone_name: String) -> Result<Arc<ShopLink>, PhoneError> {
        let invite = Invite::from_text(&invite)?;
        let phone = on_runtime(async move { Phone::connect(&invite, &phone_name, Net::Internet).await }).await??;
        Ok(Arc::new(ShopLink { phone: Arc::new(phone), waiting: Mutex::default() }))
    }

    /// Saved only after the first authorized bill arrives.
    pub fn pairing(&self) -> Option<Vec<u8>> {
        self.phone.pairing()
    }

    #[uniffi::constructor]
    pub async fn reconnect(record: Vec<u8>, phone_name: String) -> Result<Arc<ShopLink>, PhoneError> {
        let phone = on_runtime(async move { Phone::reconnect(&record, &phone_name).await }).await??;
        Ok(Arc::new(ShopLink { phone: Arc::new(phone), waiting: Mutex::default() }))
    }

    /// The shop PC's name, as it gave it.
    pub fn shop(&self) -> String {
        self.phone.shop.clone()
    }

    /// Absent on the diagnostic link.
    pub fn check_number(&self) -> Option<String> {
        self.phone.check.clone()
    }

    pub fn supports_push(&self) -> bool {
        self.phone.push
    }

    pub async fn set_push(&self, endpoint: String, public_key: String, auth: String) -> Result<bool, PhoneError> {
        let phone = self.phone.clone();
        let subscription = (!endpoint.is_empty()).then_some(retail_link::Subscription { endpoint, public_key, auth });
        Ok(on_runtime(async move { phone.alerts(subscription).await }).await??)
    }

    pub fn is_demo(&self) -> bool {
        self.phone.demo
    }

    pub async fn next_bill(&self) -> Result<CounterBill, PhoneError> {
        let phone = self.phone.clone();
        let b = on_runtime(async move { phone.next_bill().await }).await??;
        Ok(b.into())
    }

    pub async fn discount(&self, version: String, line: u32, value: String) -> Result<String, PhoneError> {
        let phone = self.phone.clone();
        let edit = retail_link::ReviewAction::Discount { line, value };
        Ok(on_runtime(async move { phone.review(version, edit).await }).await??)
    }

    pub async fn decide(&self, version: String, approve: bool, reason: String) -> Result<String, PhoneError> {
        use retail_link::ReviewAction;
        let phone = self.phone.clone();
        let action = if approve { ReviewAction::Approve { reason } } else { ReviewAction::Reject { reason } };
        Ok(on_runtime(async move { phone.review(version, action).await }).await??)
    }

    pub async fn today(&self, key: Option<String>) -> Result<DayBills, PhoneError> {
        let phone = self.phone.clone();
        let day = on_runtime(async move { phone.today(key).await }).await??;
        Ok(DayBills {
            history: day.history,
            older: day.older,
            reason: day.reason,
            tickets: day.tickets.into_iter().map(|t| BillTicket {
                key: t.key, held: t.held, title: t.title, subtitle: t.subtitle, total: t.total,
            }).collect(),
            bill: day.bill.map(Into::into),
        })
    }

    /// Sends a message and times the reply.
    pub async fn ping(&self) -> Result<PingResult, PhoneError> {
        let phone = self.phone.clone();
        let p = on_runtime(async move { phone.ping().await }).await??;
        Ok(PingResult {
            took_ms: p.took.as_millis() as u64,
            network_ms: p.rtt.map(|d| d.as_millis() as u64),
            path: p.route.into(),
        })
    }

    /// Waits for the next question from the counter.
    pub async fn next_question(&self) -> Result<Question, PhoneError> {
        let phone = self.phone.clone();
        let incoming = on_runtime(async move { phone.next_ask().await }).await??;
        let q = Question { id: incoming.ask.id, title: incoming.ask.title.clone(), detail: incoming.ask.detail.clone() };
        self.waiting.lock().unwrap().insert(q.id, incoming);
        Ok(q)
    }

    /// The owner's answer to a question.
    pub async fn answer(&self, id: u64, approve: bool) -> Result<(), PhoneError> {
        let incoming = self.waiting.lock().unwrap().remove(&id).ok_or(PhoneError::Link("That question was already answered.".into()))?;
        on_runtime(async move { incoming.answer(approve).await }).await??;
        Ok(())
    }

    /// How messages travel now.
    pub fn path(&self) -> Path {
        self.phone.route().0.into()
    }

    /// Ends the link (not `close`, which Kotlin's own AutoCloseable takes).
    pub async fn disconnect(&self) {
        let phone = self.phone.clone();
        let _ = on_runtime(async move { phone.close().await }).await;
    }
}
