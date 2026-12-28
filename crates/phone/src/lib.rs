//! The owner's phone app's Rust core (PRD §24 Phase 5): the link to the shop PC, given to the
//! Kotlin app through UniFFI. The protocol and its encryption live in `retail_link`, shared
//! with the PC, so the two never drift apart; this crate only turns it into calls Kotlin can
//! make. Everything runs on one tokio runtime of its own, and Kotlin awaits the results as
//! suspend functions, so the phone's screen never waits for the network.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use retail_link::books::{self, Found};
use retail_link::stitching::Change;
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

/// The lists on the phone's Tailoring page.
#[derive(Clone, Copy, Debug, uniffi::Enum)]
pub enum OrderList {
    ToStitch,
    Ready,
    MoneyLeft,
    All,
}

#[derive(Debug, uniffi::Record)]
pub struct StitchingPage {
    /// How many wait in each list, whichever is open.
    pub to_stitch: i64,
    pub ready: i64,
    pub money_left: i64,
    pub count: i64,
    pub rows: Vec<OrderRow>,
}

#[derive(Debug, uniffi::Record)]
pub struct OrderRow {
    pub key: String,
    pub number: String,
    pub customer: String,
    pub garments: String,
    pub state: String,
    pub day: String,
    /// "late", "soon", "good", or empty.
    pub tone: String,
    pub left: String,
}

impl From<books::OrderRow> for OrderRow {
    fn from(r: books::OrderRow) -> Self {
        OrderRow { key: r.key, number: r.number, customer: r.customer, garments: r.garments, state: r.state, day: r.day, tone: r.tone, left: r.left }
    }
}

#[derive(uniffi::Record)]
pub struct OrderSheet {
    pub row: OrderRow,
    pub jobs: Vec<OrderJob>,
    pub dates: Vec<SummaryRow>,
    pub money: Vec<SummaryRow>,
    pub notes: String,
    /// What to share; empty while there is no stitching bill.
    pub bill: String,
}

#[derive(Debug, uniffi::Record)]
pub struct OrderJob {
    pub key: String,
    pub title: String,
    pub garment: String,
    pub detail: String,
    pub measured: Vec<Taken>,
    pub points: Vec<String>,
    pub can_measure: bool,
}

/// One measurement: "Length", "42½".
#[derive(Debug, uniffi::Record)]
pub struct Taken {
    pub point: String,
    pub value: String,
}

/// A customer to measure, told from another of the same name by the end of their mobile.
#[derive(Debug, uniffi::Record)]
pub struct Person {
    pub key: String,
    pub name: String,
    pub ending: String,
}

#[derive(Debug, uniffi::Record)]
pub struct Garment {
    pub key: String,
    pub name: String,
    pub points: Vec<String>,
    pub last: Vec<Taken>,
    pub last_day: String,
}

/// What is measured, and the name it had before; empty for a new one.
#[derive(Debug, uniffi::Record)]
pub struct Point {
    pub was: String,
    pub name: String,
}

#[derive(Debug, uniffi::Record)]
pub struct Saved {
    pub ok: bool,
    pub why: String,
    pub key: String,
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
    /// The open bill can be sent to its customer.
    pub share: bool,
}

/// Which days' bills; the shop PC's clock says what today is.
#[derive(uniffi::Enum)]
pub enum Days {
    Today,
    Week,
    /// Both `YYYY-MM-DD`, both included.
    Range { from: String, to: String },
    All,
}

#[derive(uniffi::Record)]
pub struct BillRow {
    pub key: String,
    pub number: String,
    pub day: String,
    pub time: String,
    pub customer: String,
    pub items: String,
    pub paid: String,
    pub tag: String,
    pub due: bool,
    pub cancelled: bool,
    pub total: String,
}

#[derive(uniffi::Record)]
pub struct BillsPage {
    pub held: Vec<BillTicket>,
    pub bills: Vec<BillRow>,
    /// Of all the days asked, not of this page.
    pub count: i64,
    pub total: String,
    pub older: Option<String>,
}

/// A bill's PDF, and where to send it.
#[derive(uniffi::Record)]
pub struct SharedBill {
    pub file: String,
    pub words: String,
    /// The customer's mobile with the country code, or empty.
    pub phone: String,
    pub pdf: Vec<u8>,
}

/// What to look for among the products; an empty field is any.
#[derive(uniffi::Record)]
pub struct Pick {
    pub brand: String,
    pub item: String,
    pub sub_item: String,
    pub search: String,
}

impl From<Pick> for books::Pick {
    fn from(p: Pick) -> Self {
        Self { brand: p.brand, item: p.item, sub_item: p.sub_item, search: p.search }
    }
}

#[derive(Clone, Copy, uniffi::Enum)]
pub enum Facet {
    Brand,
    Item,
    SubItem,
}

#[derive(uniffi::Record)]
pub struct Choice {
    pub name: String,
    pub count: i64,
}

#[derive(uniffi::Record)]
pub struct Choices {
    /// The shop's own words for brand, item and sub-item.
    pub names: Vec<String>,
    pub choices: Vec<Choice>,
}

#[derive(uniffi::Record)]
pub struct ProductRow {
    pub key: String,
    pub brand: String,
    pub name: String,
    pub stock: String,
    pub price: String,
    pub none_left: bool,
}

#[derive(uniffi::Record)]
pub struct ProductsPage {
    pub products: Vec<ProductRow>,
    pub count: i64,
}

#[derive(uniffi::Record)]
pub struct SizeRow {
    pub size: String,
    pub colour: String,
    pub stock: String,
    pub price: String,
    pub none_left: bool,
    pub older: bool,
}

#[derive(uniffi::Record)]
pub struct ProductSheet {
    pub row: ProductRow,
    pub sizes: Vec<SizeRow>,
    pub details: Vec<SummaryRow>,
}

/// Everyone who owes, the longest unpaid first, a page at a time.
#[derive(uniffi::Record)]
pub struct DuesPage {
    /// Of everyone, not of this page.
    pub total: String,
    pub count: i64,
    pub rows: Vec<DueRow>,
}

#[derive(uniffi::Record)]
pub struct DueRow {
    pub key: String,
    pub name: String,
    pub amount: String,
    /// "45 days".
    pub since: String,
    /// "Today", "12 Dec", or empty when never.
    pub reminded: String,
    pub late: bool,
}

/// One customer who owes, with each unpaid bill.
#[derive(uniffi::Record)]
pub struct OwesSheet {
    pub row: DueRow,
    pub bills: Vec<DueBill>,
    pub can_message: bool,
    pub why_not: String,
    pub reminded_today: bool,
}

#[derive(uniffi::Record)]
pub struct DueBill {
    /// Empty for old dues, which have no bill to open.
    pub key: String,
    pub title: String,
    pub day: String,
    pub left: String,
    /// The whole bill, when part of it is paid; empty otherwise.
    pub total: String,
}

/// A dues reminder and where to send it, for the tap on WhatsApp only. Never log it.
#[derive(uniffi::Record)]
pub struct DuesReminder {
    /// The customer's mobile with the country code.
    pub phone: String,
    pub words: String,
}

impl From<books::DueRow> for DueRow {
    fn from(r: books::DueRow) -> Self {
        Self { key: r.key, name: r.name, amount: r.amount, since: r.since, reminded: r.reminded, late: r.late }
    }
}

impl From<retail_link::Ticket> for BillTicket {
    fn from(t: retail_link::Ticket) -> Self {
        Self { key: t.key, held: t.held, title: t.title, subtitle: t.subtitle, total: t.total }
    }
}

impl From<books::ProductRow> for ProductRow {
    fn from(p: books::ProductRow) -> Self {
        Self { key: p.key, brand: p.brand, name: p.name, stock: p.stock, price: p.price, none_left: p.none_left }
    }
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
            share: day.share,
            tickets: day.tickets.into_iter().map(Into::into).collect(),
            bill: day.bill.map(Into::into),
        })
    }

    /// The shop PC can look up older bills and products; an older one shows today's bills only.
    pub fn supports_books(&self) -> bool {
        self.phone.books
    }

    /// Bills of some days, a page at a time; a search looks at every day.
    pub async fn bills(&self, days: Days, search: String, older: Option<String>) -> Result<BillsPage, PhoneError> {
        let days = match days {
            Days::Today => books::Days::Today,
            Days::Week => books::Days::Week,
            Days::Range { from, to } => books::Days::Range { from, to },
            Days::All => books::Days::All,
        };
        let Found::Bills(b) = self.look(books::Question::Bills { days, search, older }).await? else { return Err(gone()) };
        Ok(BillsPage {
            held: b.held.into_iter().map(Into::into).collect(),
            bills: b.bills.into_iter().map(|r| BillRow {
                key: r.key, number: r.number, day: r.day, time: r.time, customer: r.customer, items: r.items,
                paid: r.paid, tag: r.tag, due: r.due, cancelled: r.cancelled, total: r.total,
            }).collect(),
            count: b.count,
            total: b.total,
            older: b.older,
        })
    }

    /// The bill's PDF and its customer's number, asked for only when the owner sends it.
    pub async fn share(&self, key: String) -> Result<SharedBill, PhoneError> {
        let Found::Share(b) = self.look(books::Question::Share { key }).await? else { return Err(gone()) };
        Ok(SharedBill { file: b.file, words: b.words, phone: b.phone, pdf: b.pdf })
    }

    /// The brands, items or sub-items to choose from, given what is already chosen.
    pub async fn choices(&self, by: Facet, pick: Pick) -> Result<Choices, PhoneError> {
        let by = match by {
            Facet::Brand => books::Facet::Brand,
            Facet::Item => books::Facet::Item,
            Facet::SubItem => books::Facet::SubItem,
        };
        let Found::Choices(c) = self.look(books::Question::Choices { by, pick: pick.into() }).await? else { return Err(gone()) };
        Ok(Choices { names: c.names.into(), choices: c.choices.into_iter().map(|(name, count)| Choice { name, count }).collect() })
    }

    pub async fn products(&self, pick: Pick, skip: u32) -> Result<ProductsPage, PhoneError> {
        let Found::Products(p) = self.look(books::Question::Products { pick: pick.into(), skip }).await? else { return Err(gone()) };
        Ok(ProductsPage { products: p.products.into_iter().map(Into::into).collect(), count: p.count })
    }

    pub async fn product(&self, key: String) -> Result<ProductSheet, PhoneError> {
        let Found::Product(p) = self.look(books::Question::Product { key }).await? else { return Err(gone()) };
        Ok(ProductSheet {
            row: p.row.into(),
            sizes: p.sizes.into_iter().map(|z| SizeRow {
                size: z.size, colour: z.colour, stock: z.stock, price: z.price, none_left: z.none_left, older: z.older,
            }).collect(),
            details: p.details.into_iter().map(|(label, amount)| SummaryRow { label, amount }).collect(),
        })
    }

    /// The shop PC can say who owes and record a reminder; an older one cannot.
    pub fn supports_dues(&self) -> bool {
        self.phone.dues
    }

    pub async fn dues(&self, skip: u32) -> Result<DuesPage, PhoneError> {
        let Found::Dues(d) = self.look(books::Question::Dues { skip }).await? else { return Err(gone()) };
        Ok(DuesPage { total: d.total, count: d.count, rows: d.rows.into_iter().map(Into::into).collect() })
    }

    /// One customer and their unpaid bills; not found once they have paid.
    pub async fn owes(&self, key: String) -> Result<OwesSheet, PhoneError> {
        let Found::Owes(o) = self.look(books::Question::Owes { key }).await? else { return Err(gone()) };
        Ok(OwesSheet {
            row: o.row.into(),
            bills: o.bills.into_iter().map(|b| DueBill { key: b.key, title: b.title, day: b.day, left: b.left, total: b.total }).collect(),
            can_message: o.can_message,
            why_not: o.why_not,
            reminded_today: o.reminded_today,
        })
    }

    /// The customer's number and the words, asked for only when the owner taps WhatsApp.
    pub async fn reminder(&self, key: String) -> Result<DuesReminder, PhoneError> {
        let Found::Reminder(r) = self.look(books::Question::Reminder { key }).await? else { return Err(gone()) };
        Ok(DuesReminder { phone: r.phone, words: r.words })
    }

    /// The owner says the reminder was sent; whether the shop PC recorded it. Safe to say again.
    pub async fn reminded(&self, key: String) -> Result<bool, PhoneError> {
        let phone = self.phone.clone();
        Ok(on_runtime(async move { phone.reminded(key).await }).await??)
    }

    /// The shop PC has Tailoring for the phone; an older one has not.
    pub fn supports_stitching(&self) -> bool {
        self.phone.stitching
    }

    /// A list of stitching orders, from the first down to at least `down_to`.
    pub async fn stitching(&self, list: OrderList, search: String, down_to: u32) -> Result<StitchingPage, PhoneError> {
        let list = match list {
            OrderList::ToStitch => books::OrderList::ToStitch,
            OrderList::Ready => books::OrderList::Ready,
            OrderList::MoneyLeft => books::OrderList::MoneyLeft,
            OrderList::All => books::OrderList::All,
        };
        let Found::Stitching(s) = self.look(books::Question::Stitching { list, search, down_to }).await? else { return Err(gone()) };
        Ok(StitchingPage { to_stitch: s.to_stitch, ready: s.ready, money_left: s.money_left, count: s.count, rows: s.rows.into_iter().map(Into::into).collect() })
    }

    pub async fn order(&self, key: String) -> Result<OrderSheet, PhoneError> {
        let Found::Order(o) = self.look(books::Question::Order { key }).await? else { return Err(gone()) };
        let rows = |v: Vec<(String, String)>| v.into_iter().map(|(label, amount)| SummaryRow { label, amount }).collect();
        Ok(OrderSheet {
            row: o.row.into(),
            jobs: o.jobs.into_iter().map(|j| OrderJob {
                key: j.key, title: j.title, garment: j.garment, detail: j.detail, measured: numbers(j.measured), points: j.points, can_measure: j.can_measure,
            }).collect(),
            dates: rows(o.dates),
            money: rows(o.money),
            notes: o.notes,
            bill: o.bill,
        })
    }

    /// Customers to measure, by name or mobile.
    pub async fn people(&self, search: String) -> Result<Vec<Person>, PhoneError> {
        let Found::People(p) = self.look(books::Question::People { search }).await? else { return Err(gone()) };
        Ok(p.people.into_iter().map(|p| Person { key: p.key, name: p.name, ending: p.ending }).collect())
    }

    /// What is stitched and measured, with this customer's last numbers.
    pub async fn garments(&self, customer: String) -> Result<Vec<Garment>, PhoneError> {
        let Found::Garments(g) = self.look(books::Question::Garments { customer }).await? else { return Err(gone()) };
        Ok(g.garments.into_iter().map(|g| Garment { key: g.key, name: g.name, points: g.points, last: numbers(g.last), last_day: g.last_day }).collect())
    }

    /// Saves a customer's numbers for a garment: one the shop has, by key, or a new one with a
    /// name and a mobile. `shown` is what [`ShopLink::garments`] gave. Safe to say again.
    pub async fn measure(&self, customer: String, name: String, mobile: String, garment: String, shown: Vec<Taken>, taken: Vec<Taken>) -> Result<Saved, PhoneError> {
        self.stitch(Change::Measure { customer, name, phone: mobile, garment, shown: pairs(shown), taken: pairs(taken) }).await
    }

    /// Corrects the numbers of a garment on an order. Safe to say again.
    pub async fn measure_job(&self, order: String, job: String, shown: Vec<Taken>, taken: Vec<Taken>) -> Result<Saved, PhoneError> {
        self.stitch(Change::MeasureJob { order, job, shown: pairs(shown), taken: pairs(taken) }).await
    }

    /// Saves a garment and what is measured for it; no key for a new one. Safe to say again.
    pub async fn save_garment(&self, garment: String, was: String, points_were: Vec<String>, name: String, points: Vec<Point>) -> Result<Saved, PhoneError> {
        let points = points.into_iter().map(|p| (p.was, p.name)).collect();
        self.stitch(Change::Garment { garment, was, points_were, name, points }).await
    }

    pub async fn remove_garment(&self, garment: String, name: String) -> Result<Saved, PhoneError> {
        self.stitch(Change::RemoveGarment { garment, name }).await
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

fn gone() -> PhoneError {
    PhoneError::Link("Not found".into())
}

fn pairs(v: Vec<Taken>) -> Vec<(String, String)> {
    v.into_iter().map(|t| (t.point, t.value)).collect()
}

fn numbers(v: Vec<(String, String)>) -> Vec<Taken> {
    v.into_iter().map(|(point, value)| Taken { point, value }).collect()
}

impl ShopLink {
    async fn stitch(&self, change: Change) -> Result<Saved, PhoneError> {
        let phone = self.phone.clone();
        let s = on_runtime(async move { phone.stitch(change).await }).await??;
        Ok(Saved { ok: s.ok, why: s.why, key: s.key })
    }

    async fn look(&self, question: books::Question) -> Result<Found, PhoneError> {
        let phone = self.phone.clone();
        on_runtime(async move { phone.look(question).await }).await??.ok_or_else(|| PhoneError::Link("Not available".into()))
    }
}
