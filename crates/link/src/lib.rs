//! The encrypted link between the shop PC and the owner's phone (PRD §24 Phase 5).
//!
//! iroh carries it: a QUIC connection to a device named by its public key. It goes direct
//! when it can (the shop's Wi-Fi, IPv6, or a hole punched through the routers) and otherwise
//! through a relay, which forwards encrypted bytes it cannot read. Nothing in between is run
//! by us, and only a phone holding the shop's invitation can connect.
//!
//! The diagnostic link and the paired counter use separate listeners. Only the latter
//! admits one phone per listener, first by check number and grant, then by its pinned key.

pub mod books;
pub mod stitching;
#[cfg(feature = "push")]
pub mod push;

use std::net::IpAddr;
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use iroh::address_lookup::{AddrFilter, DnsAddressLookup, PkarrPublisher, PkarrResolver};
use iroh::endpoint::{Builder, Connection, IncomingAddr, RecvStream, SendStream, default_relay_mode, presets};
use iroh::{Endpoint, EndpointAddr, RelayMode, RelayUrl, TransportAddr};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, mpsc, watch};

/// The protocol's name in every connection: a phone or PC speaking another version is refused
/// before anything is read.
pub const ALPN: &[u8] = b"local-retail/link/1";
/// How long an invitation works after the PC shows it.
pub const INVITE_LIFE: Duration = Duration::from_secs(10 * 60);
/// How long the owner has to answer a question from the counter.
pub const ANSWER_TIME: Duration = Duration::from_secs(3 * 60);
const INVITE_PREFIX: &str = "LR1.";
/// No message is larger than this; a bigger one is refused, not read.
const MAX_MESSAGE: usize = 64 * 1024;
const CONNECT_TIME: Duration = Duration::from_secs(30);
const REPLY_TIME: Duration = Duration::from_secs(15);
/// A lookup can wait for a bill's PDF, whose first one after the PC starts reads its fonts.
const LOOK_TIME: Duration = Duration::from_secs(45);
/// What the phone shows while nobody is signed in on the PC. The owner's bills, dues and
/// products stay open: the pairing lets the phone in, not whoever sits at the PC (the user,
/// 2026-12-28). Never "Locked": phone apps up to 1.2.0 close everything on that word.
pub const SIGNED_OUT: &str = "No one signed in";
/// How long a new code waits for the relay.
const RELAY_TIME: Duration = Duration::from_secs(15);

#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    #[error("That is not a Local Retail invitation. Scan the code on the shop PC again.")]
    NotAnInvite,
    #[error("The shop PC did not answer ({0}). Check that Local Retail is open.")]
    Unreachable(String),
    #[error("The shop PC did not let this phone in: {0}")]
    Refused(String),
    #[error("The connection to the shop PC was lost ({0}).")]
    Lost(String),
    #[error("No phone is connected yet.")]
    NoPhone,
    #[error("The owner did not answer within {} minutes.", ANSWER_TIME.as_secs() / 60)]
    NoAnswer,
    #[error("The link could not start: {0}")]
    Start(String),
}

fn lost(e: impl std::fmt::Display) -> LinkError {
    LinkError::Lost(e.to_string())
}

/// Which networks the link may use. Tests use only this computer, so they never reach the
/// internet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Net {
    /// Direct when it can be, through iroh's public relays otherwise.
    Internet,
    /// Direct addresses only: no relay and no address lookup.
    LocalOnly,
}

// A shop publishes only its relay location under its per-owner public key.
// A phone resolves that key but never publishes its own address. Neither
// lookup nor the relay grants permission to read a bill.
fn link_builder(net: Net, shop: bool) -> Builder {
    let builder = Endpoint::builder(presets::Minimal);
    if net == Net::LocalOnly { return builder; }
    let builder = builder.relay_mode(default_relay_mode());
    if shop {
        builder.addr_filter(AddrFilter::relay_only()).address_lookup(PkarrPublisher::n0_dns())
    } else {
        builder.address_lookup(PkarrResolver::n0_dns()).address_lookup(DnsAddressLookup::n0_dns())
    }
}

fn shop_builder(net: Net, system_roots: bool) -> Builder {
    let builder = link_builder(net, true).alpns(vec![ALPN.to_vec()]);
    shop_tls(builder, system_roots)
}

fn shop_tls(builder: Builder, system_roots: bool) -> Builder {
    #[cfg(feature = "system-roots")]
    if system_roots { return builder.ca_tls_config(iroh::tls::CaTlsConfig::system()); }
    #[cfg(not(feature = "system-roots"))]
    let _ = system_roots;
    builder
}

fn relay_mode(address: &str) -> Result<RelayMode, LinkError> {
    let url: RelayUrl = address.parse().map_err(|_| LinkError::Start("Invalid relay".into()))?;
    if url.scheme() != "https" || url.host_str().is_none() || !url.username().is_empty()
        || url.password().is_some() || url.path() != "/" || url.query().is_some() || url.fragment().is_some()
    {
        return Err(LinkError::Start("Use an HTTPS relay host".into()));
    }
    Ok(RelayMode::custom([url]))
}

/// Test with an ephemeral identity. No discovery publisher, counter listener,
/// pairing key, phone address or bill participates in this check.
pub async fn check_relay(address: &str) -> Result<(), LinkError> {
    let builder = Endpoint::builder(presets::Minimal).relay_mode(relay_mode(address)?);
    let endpoint = shop_tls(builder, true).bind().await.map_err(|e| LinkError::Start(e.to_string()))?;
    let ready = tokio::time::timeout(Duration::from_secs(10), endpoint.online()).await.is_ok()
        && endpoint.addr().relay_urls().next().is_some();
    endpoint.close().await;
    if ready { Ok(()) } else { Err(LinkError::Unreachable("Relay unavailable".into())) }
}

/// What the PC's QR code holds: how to reach the PC, the shop's name, and a one-time code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Invite {
    pub shop: String,
    pub addr: EndpointAddr,
    pub code: String,
}

/// The most addresses on the PC's own network an invitation carries (IPv4 first): enough for
/// a phone on the shop's Wi-Fi, few enough to keep the QR code easy to scan.
const INVITE_ADDRS: usize = 3;
const INVITE_SHOP_CHARS: usize = 40;

impl Invite {
    /// The text in the QR code: "LR1." and the invitation packed into bytes, written in capital
    /// letters and digits. QR codes hold those most compactly, so the code has few, large dots
    /// that a phone reads easily off a shop PC's screen; and a code from anything else is told
    /// apart at once.
    pub fn to_text(&self) -> String {
        let mut b = vec![1u8];
        b.extend_from_slice(self.addr.id.as_bytes());
        put(&mut b, &B64.decode(&self.code).unwrap_or_default());
        // The relay's address without "https://", which every relay has.
        let relay = self.addr.relay_urls().next().map(|u| u.to_string()).unwrap_or_default();
        put(&mut b, relay.strip_prefix("https://").unwrap_or(&relay).as_bytes());
        let mut ips: Vec<_> = self.addr.ip_addrs().copied().collect();
        ips.sort_by_key(|a| (!a.is_ipv4(), !is_local(a.ip())));
        ips.truncate(INVITE_ADDRS);
        b.push(ips.len() as u8);
        for a in ips {
            match a.ip() {
                IpAddr::V4(v4) => put(&mut b, &v4.octets()),
                IpAddr::V6(v6) => put(&mut b, &v6.octets()),
            }
            b.extend_from_slice(&a.port().to_be_bytes());
        }
        put(&mut b, self.shop.chars().take(INVITE_SHOP_CHARS).collect::<String>().as_bytes());
        format!("{INVITE_PREFIX}{}", base32(&b))
    }

    pub fn from_text(text: &str) -> Result<Invite, LinkError> {
        let body = text.trim().strip_prefix(INVITE_PREFIX).ok_or(LinkError::NotAnInvite)?;
        unpack(&from_base32(body).ok_or(LinkError::NotAnInvite)?).ok_or(LinkError::NotAnInvite)
    }
}

/// A length byte and the bytes.
fn put(b: &mut Vec<u8>, bytes: &[u8]) {
    b.push(bytes.len().min(255) as u8);
    b.extend_from_slice(&bytes[..bytes.len().min(255)]);
}

/// Reads an invitation's bytes in order.
struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let s = self.b.get(self.at..self.at + n)?;
        self.at += n;
        Some(s)
    }

    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    /// A length byte and that many bytes.
    fn field(&mut self) -> Option<&'a [u8]> {
        let n = self.byte()? as usize;
        self.take(n)
    }
}

fn unpack(b: &[u8]) -> Option<Invite> {
    let mut r = Reader { b, at: 0 };
    if r.byte()? != 1 {
        return None;
    }
    let mut addr = EndpointAddr::new(iroh::PublicKey::from_bytes(r.take(32)?.try_into().ok()?).ok()?);
    let code = B64.encode(r.field()?);
    let relay = std::str::from_utf8(r.field()?).ok()?;
    if !relay.is_empty() {
        let url = if relay.contains("://") { relay.to_string() } else { format!("https://{relay}") };
        addr = addr.with_relay_url(url.parse().ok()?);
    }
    for _ in 0..r.byte()? {
        let ip: IpAddr = match r.field()? {
            f if f.len() == 4 => <[u8; 4]>::try_from(f).ok()?.into(),
            f if f.len() == 16 => <[u8; 16]>::try_from(f).ok()?.into(),
            _ => return None,
        };
        let port = u16::from_be_bytes(r.take(2)?.try_into().ok()?);
        addr = addr.with_ip_addr((ip, port).into());
    }
    let shop = std::str::from_utf8(r.field()?).ok()?.to_string();
    (r.at == b.len()).then_some(Invite { shop, addr, code })
}

const BASE32: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// RFC 4648 base 32 without padding: capital letters and digits only.
fn base32(bytes: &[u8]) -> String {
    let (mut out, mut acc, mut bits) = (String::new(), 0u32, 0u32);
    for &byte in bytes {
        acc = (acc << 8) | byte as u32;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(BASE32[((acc >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(BASE32[((acc << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn from_base32(text: &str) -> Option<Vec<u8>> {
    let (mut out, mut acc, mut bits) = (Vec::new(), 0u32, 0u32);
    for c in text.bytes() {
        let v = BASE32.iter().position(|&b| b == c.to_ascii_uppercase())? as u32;
        acc = (acc << 5) | v;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

/// Provided over the authenticated counter connection only. Never log these fields.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Subscription {
    pub endpoint: String,
    pub public_key: String,
    pub auth: String,
}

impl std::fmt::Debug for Subscription {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Subscription(redacted)")
    }
}

type StitchHandler = Box<dyn Fn(stitching::Change, tokio::sync::oneshot::Sender<stitching::Saved>) + Send + Sync>;
type RemindedHandler = Box<dyn Fn(String, tokio::sync::oneshot::Sender<bool>) + Send + Sync>;
type SubscriptionHandler = Box<dyn Fn(Option<Subscription>, tokio::sync::oneshot::Sender<bool>) + Send + Sync>;

/// What the phone asks the PC, one request to a stream.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Request {
    Hello { code: String, phone: String, #[serde(default)] counter: bool, #[serde(default)] remember: bool, #[serde(default)] reviews: bool },
    Ping { n: u32 },
    Alerts { subscription: Option<Subscription> },
    Today { key: Option<String> },
    Review { version: String, action: ReviewAction },
    Look { question: books::Question },
    /// The owner sent this customer a dues reminder on WhatsApp.
    Reminded { key: String },
    Stitch { change: stitching::Change },
}

/// The PC's reply to a request.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Reply {
    Welcome { shop: String, #[serde(default)] counter: bool, #[serde(default)] demo: bool, #[serde(default)] push: bool, #[serde(default)] books: bool, #[serde(default)] dues: bool, #[serde(default)] stitching: bool },
    Refused { why: String },
    Pong { n: u32 },
}

/// A question from the counter to the owner's phone, on a stream the PC opens: a few words the
/// phone shows large ("₹100 off") and what they are about ("Bill 1001"), never a sentence.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Ask {
    pub id: u64,
    pub title: String,
    pub detail: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct Answer {
    id: u64,
    approve: bool,
}

async fn send<T: Serialize>(s: &mut SendStream, msg: &T) -> Result<(), LinkError> {
    let bytes = serde_json::to_vec(msg).map_err(lost)?;
    s.write_all(&bytes).await.map_err(lost)?;
    s.finish().map_err(lost)
}

async fn receive<T: for<'de> Deserialize<'de>>(r: &mut RecvStream, wait: Duration) -> Result<T, LinkError> {
    let bytes = tokio::time::timeout(wait, r.read_to_end(MAX_MESSAGE)).await.map_err(|_| LinkError::Lost("no reply".into()))?.map_err(lost)?;
    serde_json::from_slice(&bytes).map_err(lost)
}

/// How a connection's messages travel right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Direct, both on the same network (the shop's Wi-Fi).
    SameNetwork,
    /// Direct over the internet, through a hole punched in the routers or over IPv6.
    Direct,
    /// Through the relay, still end-to-end encrypted.
    Relay,
    /// Not settled yet.
    Finding,
}

impl Route {
    pub fn words(self) -> &'static str {
        match self {
            Route::SameNetwork => "direct, same Wi-Fi",
            Route::Direct => "direct over the internet",
            Route::Relay => "through the relay",
            Route::Finding => "finding the way",
        }
    }
}

/// The route a connection uses now, and its round-trip time on that route.
pub fn route_of(conn: &Connection) -> (Route, Option<Duration>) {
    let paths = conn.paths();
    let Some(p) = paths.iter().find(|p| p.is_selected()) else { return (Route::Finding, None) };
    let route = match p.remote_addr() {
        _ if p.is_relay() => Route::Relay,
        TransportAddr::Ip(a) if is_local(a.ip()) => Route::SameNetwork,
        _ => Route::Direct,
    };
    (route, Some(p.rtt()))
}

/// A private, link-local, or loopback address: the other device is on the same network.
fn is_local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_private() || v4.is_link_local() || v4.is_loopback() || (v4.octets()[0] == 100 && (64..128).contains(&v4.octets()[1])),
        IpAddr::V6(v6) => v6.is_loopback() || (v6.segments()[0] & 0xfe00) == 0xfc00 || (v6.segments()[0] & 0xffc0) == 0xfe80,
    }
}

fn one_time_code() -> Result<String, LinkError> {
    let mut b = [0u8; 12];
    getrandom::fill(&mut b).map_err(|e| LinkError::Start(e.to_string()))?;
    Ok(B64.encode(b))
}

/// Formatted on the PC by the same preview that fills the till. No customer contact data,
/// payment identifiers or database IDs cross this boundary.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LiveBill {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<Review>,
    #[serde(default)]
    pub held: i32,
    #[serde(default)]
    pub margin: String,
    pub state: String,
    pub cashier: String,
    pub customer: String,
    pub items: String,
    pub total: String,
    pub lines: Vec<LiveLine>,
    pub summary: Vec<(String, String)>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct LiveLine {
    #[serde(default)]
    pub selling: String,
    #[serde(default)]
    pub floor: String,
    #[serde(default)]
    pub margin: String,
    #[serde(default)]
    pub below: bool,
    #[serde(default)]
    pub service: bool,
    pub name: String,
    pub detail: String,
    pub qty: String,
    pub price: String,
    pub discount: String,
    pub amount: String,
    pub note: String,
}

/// Every proposal receives a fresh, opaque version. No cart, price, owner ID
/// or permission supplied by the phone is ever used to post a sale.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Review {
    /// Stable across previews. Never valid as an approval token.
    #[serde(default)]
    pub alert_id: String,
    #[serde(default)]
    pub expires_at: i64,
    pub version: String,
    pub alerts: Vec<String>,
    /// Manual discount inputs only. Empty for exchange bills.
    pub discounts: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub enum ReviewAction {
    Discount { line: u32, value: String },
    Approve { reason: String },
    Reject { reason: String },
}

type ReviewHandler = Box<dyn Fn(String, ReviewAction, tokio::sync::oneshot::Sender<String>) + Send + Sync>;

/// The index contains only display fields. Opening a ticket fetches its lines separately.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Ticket {
    pub key: String,
    pub held: bool,
    pub title: String,
    pub subtitle: String,
    pub total: String,
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Today {
    pub tickets: Vec<Ticket>,
    pub bill: Option<LiveBill>,
    #[serde(default)]
    pub history: bool,
    #[serde(default)]
    pub older: Option<String>,
    #[serde(default)]
    pub reason: String,
    /// The bill can be sent to its customer.
    #[serde(default)]
    pub share: bool,
}

type BooksReader = Arc<dyn Fn(books::Question) -> Option<books::Found> + Send + Sync>;
type TodayReader = Arc<dyn Fn(Option<String>) -> Option<Today> + Send + Sync>;

const MAX_BILL: usize = 4 * 1024 * 1024;

fn check_number(shop: iroh::PublicKey, phone: iroh::PublicKey) -> String {
    let mut hash = blake3::Hasher::new_derive_key("Local Retail counter session v1");
    hash.update(shop.as_bytes());
    hash.update(phone.as_bytes());
    let digits = u32::from_be_bytes(hash.finalize().as_bytes()[..4].try_into().unwrap()) % 1_000_000;
    format!("{digits:06}")
}

/// Private PC key, public phone key and listener port. Never log or serialize to a QR.
#[derive(Clone)]
pub struct CounterKeys {
    pub secret: [u8; 32],
    pub phone: [u8; 32],
    pub port: u16,
}

struct Counter {
    demo: bool,
    paired: OnceLock<[u8; 32]>,
    claimed: AtomicBool,
    active: Mutex<Option<Connection>>,
    reader: OnceLock<TodayReader>,
    books: OnceLock<BooksReader>,
    reviews: AtomicBool,
    handler: OnceLock<ReviewHandler>,
    subscribe: OnceLock<SubscriptionHandler>,
    reminded: OnceLock<RemindedHandler>,
    stitch: OnceLock<StitchHandler>,
    latest: watch::Sender<Option<Arc<LiveBill>>>,
}

// A slow phone skips superseded drafts. At most one complete snapshot is in flight.
async fn stream_bills(shop: Arc<Shop>, conn: Connection, mut bills: watch::Receiver<Option<Arc<LiveBill>>>) {
    loop {
        let current = bills.borrow_and_update().clone();
        if let Some(bill) = current {
            if !shop.allowed(&conn) { break; }
            let Ok(bytes) = serde_json::to_vec(&*bill) else { break };
            if bytes.len() > MAX_BILL { break; }
            let sent = async {
                let mut stream = conn.open_uni().await.ok()?;
                stream.write_all(&bytes).await.ok()?;
                stream.finish().ok()?;
                stream.stopped().await.ok()
            };
            if !matches!(tokio::time::timeout(REPLY_TIME, sent).await, Ok(Some(None))) { break; }
        }
        tokio::select! {
            _ = conn.closed() => return,
            result = bills.changed() => if result.is_err() { break; },
        }
    }
    conn.close(1u32.into(), b"counter stopped");
}

/// What the shop PC's link tells its screen.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Connected { phone: String, route: Route },
    Check { number: String, phone: String, key: [u8; 32] },
    Refused { why: String },
    Pinged { phone: String, n: u32, route: Route, rtt: Option<Duration> },
    Gone { phone: String },
}

/// How a question to the phone went.
#[derive(Clone, Debug, PartialEq)]
pub struct Asked {
    pub phone: String,
    pub approved: bool,
    /// From sending the question to the answer arriving, the owner's reading time included.
    pub took: Duration,
    pub route: Route,
}

/// The shop PC's side: it listens, lets in a phone with the right code, answers its pings, and
/// asks it questions.
pub struct Shop {
    endpoint: Endpoint,
    net: Net,
    shop: String,
    code: String,
    made: Instant,
    phones: Arc<Mutex<Vec<(String, Connection)>>>,
    next_ask: AtomicU64,
    counter: Option<Counter>,
    stopped: AtomicBool,
}

impl Shop {
    /// Starts listening. Events go to the returned receiver until the link is closed.
    pub async fn start(shop: &str, net: Net, system_roots: bool) -> Result<(Arc<Shop>, mpsc::UnboundedReceiver<Event>), LinkError> {
        let endpoint = shop_builder(net, system_roots).bind().await.map_err(|e| LinkError::Start(e.to_string()))?;
        Self::listen(shop, net, endpoint, None)
    }

    /// A different identity per owner lets the PC destroy one pairing independently.
    /// Keep the same IPv4 port when restarting so a phone can reach its saved address.
    pub async fn start_counter(shop: &str, demo: bool, saved: Option<CounterKeys>, net: Net) -> Result<(Arc<Shop>, mpsc::UnboundedReceiver<Event>), LinkError> {
        Self::start_counter_with_relay(shop, demo, saved, net, None).await
    }

    pub async fn start_counter_with_relay(shop: &str, demo: bool, saved: Option<CounterKeys>, net: Net, relay: Option<&str>) -> Result<(Arc<Shop>, mpsc::UnboundedReceiver<Event>), LinkError> {
        let port = saved.as_ref().map_or(0, |keys| keys.port);
        let addr = std::net::SocketAddrV4::new(std::net::Ipv4Addr::UNSPECIFIED, port);
        // QUIC shutdown can briefly retain the old socket. Retry only a saved
        // address, off the UI thread. Never silently switch the phone to a new port.
        let mut delays = [50, 100, 200, 400, 800, 1600].into_iter();
        let endpoint = loop {
            let mut builder = shop_builder(net, true).clear_ip_transports();
            if net == Net::Internet && let Some(address) = relay {
                builder = builder.relay_mode(relay_mode(address)?);
            }
            if let Some(keys) = &saved {
                builder = builder.secret_key(iroh::SecretKey::from_bytes(&keys.secret));
            }
            let configured = builder.bind_addr(addr).map_err(|e| LinkError::Start(e.to_string()))?;
            match configured.bind().await {
                Ok(endpoint) => break endpoint,
                Err(e) => {
                    let Some(ms) = delays.next().filter(|_| saved.is_some()) else {
                        return Err(LinkError::Start(e.to_string()));
                    };
                    tokio::time::sleep(Duration::from_millis(ms)).await;
                }
            }
        };
        let paired = OnceLock::new();
        if let Some(keys) = saved {
            let _ = paired.set(keys.phone);
        }
        let counter = Counter { demo, paired, reviews: AtomicBool::new(false), handler: OnceLock::new(), subscribe: OnceLock::new(), reminded: OnceLock::new(), stitch: OnceLock::new(), reader: OnceLock::new(), books: OnceLock::new(), claimed: AtomicBool::new(false), active: Mutex::default(), latest: watch::channel(None).0 };
        Self::listen(shop, net, endpoint, Some(counter))
    }

    /// Install once for this owner. SQLite work runs outside both the till and network loops.
    pub fn on_today(&self, read: impl Fn(Option<String>) -> Option<Today> + Send + Sync + 'static) {
        if let Some(counter) = &self.counter {
            let _ = counter.reader.set(Arc::new(read));
        }
    }

    /// Only for the paired phone, once the PC has let it in: checked before and after reading.
    async fn read<T: Send + 'static>(&self, conn: &Connection, read: impl FnOnce() -> Option<T> + Send + 'static) -> Option<T> {
        let counter = self.counter.as_ref()?;
        let allowed = || {
            self.allowed(conn) && counter.paired.get() == Some(conn.remote_id().as_bytes())
                && counter.latest.borrow().as_ref().is_some_and(|b| !b.state.is_empty())
                && conn.close_reason().is_none()
        };
        if !allowed() { return None; }
        let result = tokio::task::spawn_blocking(read).await.ok()??;
        allowed().then_some(result)
    }

    async fn today(&self, conn: &Connection, key: Option<String>) -> Option<Today> {
        let read = self.counter.as_ref()?.reader.get()?.clone();
        self.read(conn, move || read(key)).await
    }

    /// Answers the phone's lookups; runs off the caller's thread, like [`Shop::on_today`].
    pub fn on_look(&self, read: impl Fn(books::Question) -> Option<books::Found> + Send + Sync + 'static) {
        if let Some(counter) = &self.counter {
            let _ = counter.books.set(Arc::new(read));
        }
    }

    async fn look(&self, conn: &Connection, question: books::Question) -> Option<books::Found> {
        let read = self.counter.as_ref()?.books.get()?.clone();
        self.read(conn, move || read(question)).await
    }

    pub fn on_review(&self, handler: impl Fn(String, ReviewAction, tokio::sync::oneshot::Sender<String>) + Send + Sync + 'static) {
        if let Some(c) = &self.counter {
            let _ = c.handler.set(Box::new(handler));
        }
    }

    pub fn on_subscription(&self, save: impl Fn(Option<Subscription>, tokio::sync::oneshot::Sender<bool>) + Send + Sync + 'static) {
        if let Some(c) = &self.counter {
            let _ = c.subscribe.set(Box::new(save));
        }
    }

    /// The active connection of the paired phone, once the PC has let it in.
    async fn may_write(&self, conn: &Connection) -> Option<&Counter> {
        let c = self.counter.as_ref()?;
        (self.allowed(conn) && c.paired.get() == Some(conn.remote_id().as_bytes())
            && c.active.lock().await.as_ref()?.stable_id() == conn.stable_id()
            && c.latest.borrow().is_some()).then_some(c)
    }

    async fn subscribe(&self, conn: &Connection, subscription: Option<Subscription>) -> Option<bool> {
        if subscription.is_some() && self.net != Net::Internet { return None; }
        let c = self.may_write(conn).await?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        c.subscribe.get()?(subscription, tx);
        tokio::time::timeout(REPLY_TIME, rx).await.ok()?.ok()
    }

    /// Records a dues reminder the owner sent. Saying it twice must be safe: the reply can be
    /// lost after it was saved.
    pub fn on_reminded(&self, save: impl Fn(String, tokio::sync::oneshot::Sender<bool>) + Send + Sync + 'static) {
        if let Some(c) = &self.counter {
            let _ = c.reminded.set(Box::new(save));
        }
    }

    async fn reminded(&self, conn: &Connection, key: String) -> Option<bool> {
        let c = self.may_write(conn).await?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        c.reminded.get()?(key, tx);
        tokio::time::timeout(REPLY_TIME, rx).await.ok()?.ok()
    }

    /// Saves measurements and garments from the phone. Saying it twice must be safe, as above.
    pub fn on_stitch(&self, save: impl Fn(stitching::Change, tokio::sync::oneshot::Sender<stitching::Saved>) + Send + Sync + 'static) {
        if let Some(c) = &self.counter {
            let _ = c.stitch.set(Box::new(save));
        }
    }

    async fn stitch(&self, conn: &Connection, change: stitching::Change) -> Option<stitching::Saved> {
        let c = self.may_write(conn).await?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        c.stitch.get()?(change, tx);
        tokio::time::timeout(REPLY_TIME, rx).await.ok()?.ok()
    }

    pub fn supports_reviews(&self) -> bool {
        self.counter.as_ref().is_some_and(|c| c.reviews.load(Ordering::Acquire))
    }

    async fn review(&self, conn: &Connection, version: String, action: ReviewAction) -> Option<String> {
        let c = self.counter.as_ref()?;
        if !self.allowed(conn) || !self.supports_reviews() || c.paired.get() != Some(conn.remote_id().as_bytes())
            || version.is_empty() || version.len() > 96
            || c.active.lock().await.as_ref()?.stable_id() != conn.stable_id()
            || c.latest.borrow().as_ref()?.review.as_ref()?.version != version
        {
            return None;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        c.handler.get()?(version, action, tx);
        tokio::time::timeout(REPLY_TIME, rx).await.ok()?.ok()
    }

    pub fn keys(&self, phone: [u8; 32]) -> Option<CounterKeys> {
        let port = self.endpoint.bound_sockets().into_iter().find(|a| a.is_ipv4())?.port();
        Some(CounterKeys { secret: self.endpoint.secret_key().to_bytes(), phone, port })
    }

    /// Pin the key from the confirmed Check event. An invitation is never reusable.
    pub fn remember(&self, key: [u8; 32]) {
        if let Some(counter) = &self.counter {
            let _ = counter.paired.set(key);
        }
    }

    /// Called only after the desktop has verified the owner's PIN for this exact listener.
    pub fn publish(&self, bill: LiveBill) {
        if let Some(counter) = &self.counter {
            counter.latest.send_if_modified(|last| {
                if last.as_deref() == Some(&bill) { return false; }
                *last = Some(Arc::new(bill));
                true
            });
        }
    }

    fn listen(shop: &str, net: Net, endpoint: Endpoint, counter: Option<Counter>) -> Result<(Arc<Shop>, mpsc::UnboundedReceiver<Event>), LinkError> {
        let s = Arc::new(Shop { endpoint, net, stopped: AtomicBool::new(false), shop: shop.to_string(), counter, code: one_time_code()?, made: Instant::now(), phones: Arc::default(), next_ask: AtomicU64::new(1) });
        let (tx, rx) = mpsc::unbounded_channel();
        let me = s.clone();
        tokio::spawn(async move {
            while let Some(incoming) = me.endpoint.accept().await {
                if net == Net::LocalOnly && !matches!(incoming.remote_addr(), IncomingAddr::Ip(a) if is_local(a.ip())) {
                    incoming.refuse();
                    continue;
                }
                let (me, tx) = (me.clone(), tx.clone());
                tokio::spawn(async move {
                    if let Ok(conn) = incoming.await {
                        me.serve(conn, tx).await;
                    }
                });
            }
        });
        Ok((s, rx))
    }

    /// The invitation for the QR code. On the internet it waits for the relay, which takes about
    /// 4 seconds: without it in the code, a phone on mobile data has no way in. With no internet
    /// the code still works on the shop's own network.
    pub async fn invite(&self) -> Invite {
        if self.net == Net::Internet {
            let _ = tokio::time::timeout(RELAY_TIME, self.endpoint.online()).await;
        }
        Invite { shop: self.shop.clone(), addr: self.endpoint.addr(), code: self.code.clone() }
    }

    // Recheck on every operation as a QUIC path may change after pairing.
    fn allowed(&self, conn: &Connection) -> bool {
        if self.stopped.load(Ordering::Acquire) { return false; }
        // The initial address was checked before accepting. A new connection
        // can have no selected path yet. Reject any non-local path thereafter.
        self.net == Net::Internet || conn.paths().iter().all(|p| {
            matches!(p.remote_addr(), TransportAddr::Ip(a) if is_local(a.ip()))
        })
    }

    /// Close the authorization gate synchronously before the listener task winds down.
    pub fn stop_sharing(&self) {
        self.stopped.store(true, Ordering::Release);
    }

    /// One phone's connection: its hello, then its pings, until it goes.
    async fn serve(self: Arc<Self>, conn: Connection, tx: mpsc::UnboundedSender<Event>) {
        let Ok(Ok((mut send_s, mut recv_s))) = tokio::time::timeout(REPLY_TIME, conn.accept_bi()).await else { return };
        let Ok(Request::Hello { code, phone, counter: supported, remember, reviews }) = receive(&mut recv_s, REPLY_TIME).await else { return };
        if !self.allowed(&conn) {
            conn.close(1u32.into(), b"unavailable");
            return;
        }
        let paired = self.counter.as_ref().and_then(|c| c.paired.get());
        let resume = paired.is_some();
        let why = if let Some(key) = paired {
            if !supported || !remember || !code.is_empty() || conn.remote_id().as_bytes() != key {
                Some("phone not paired")
            } else { None }
        } else if code != self.code {
            Some("this code is not the one on the shop PC now")
        } else if self.made.elapsed() > INVITE_LIFE {
            Some("the code has expired")
        } else if self.counter.is_some() && (!supported || !remember) {
            Some("update the phone app first")
        } else { None };
        let why = why.or_else(|| self.counter.as_ref().and_then(|c| {
            (!resume && c.claimed.swap(true, Ordering::AcqRel)).then_some("code already used")
        }));
        if let Some(why) = why {
            let _ = send(&mut send_s, &Reply::Refused { why: why.into() }).await;
            let _ = tx.send(Event::Refused { why: format!("{phone}: {why}") });
            // Give the refusal time to arrive before the connection closes.
            tokio::time::sleep(Duration::from_millis(500)).await;
            conn.close(1u32.into(), b"refused");
            return;
        }
        let welcome = Reply::Welcome {
            shop: self.shop.clone(),
            counter: self.counter.is_some(),
            demo: self.counter.as_ref().is_some_and(|c| c.demo),
            push: self.counter.is_some() && self.net == Net::Internet && cfg!(feature = "push"),
            books: self.counter.is_some(),
            dues: self.counter.is_some(),
            stitching: self.counter.is_some(),
        };
        if send(&mut send_s, &welcome).await.is_err() {
            if self.counter.is_some() && !resume { let _ = tx.send(Event::Gone { phone }); }
            return;
        }
        if let Some(counter) = &self.counter {
            // Android may have been killed without sending a close. Only a new
            // authenticated connection from the pinned key may replace that socket.
            let mut active = counter.active.lock().await;
            if let Some(previous) = active.replace(conn.clone()) {
                previous.close(0u32.into(), b"reconnected");
            }
            // A returning connection never inherits the last draft from a previous connection.
            counter.reviews.store(reviews, Ordering::Release);
            counter.latest.send_replace(None);
            if resume {
                let _ = tx.send(Event::Connected { phone: phone.clone(), route: route_of(&conn).0 });
            } else {
                let number = check_number(self.endpoint.id(), conn.remote_id());
                let _ = tx.send(Event::Check { number, phone: phone.clone(), key: *conn.remote_id().as_bytes() });
            }
            tokio::spawn(stream_bills(self.clone(), conn.clone(), counter.latest.subscribe()));
        } else {
            self.phones.lock().await.push((phone.clone(), conn.clone()));
            let _ = tx.send(Event::Connected { phone: phone.clone(), route: route_of(&conn).0 });
        }
        while let Ok((mut send_s, mut recv_s)) = conn.accept_bi().await {
            if !self.allowed(&conn) {
                conn.close(1u32.into(), b"unavailable");
                break;
            }
            match receive(&mut recv_s, REPLY_TIME).await {
                Ok(Request::Ping { n }) => {
                    let _ = send(&mut send_s, &Reply::Pong { n }).await;
                    let (route, rtt) = route_of(&conn);
                    let _ = tx.send(Event::Pinged { phone: phone.clone(), n, route, rtt });
                }
                Ok(Request::Alerts { subscription }) => {
                    let saved = self.subscribe(&conn, subscription).await.unwrap_or(false);
                    let _ = send(&mut send_s, &saved).await;
                }
                Ok(Request::Reminded { key }) => {
                    let saved = self.reminded(&conn, key).await.unwrap_or(false);
                    let _ = send(&mut send_s, &saved).await;
                }
                Ok(Request::Stitch { change }) => {
                    let saved = self.stitch(&conn, change).await.unwrap_or_default();
                    let _ = send(&mut send_s, &saved).await;
                }
                Ok(Request::Review { version, action }) => {
                    let reply = self.review(&conn, version, action).await.unwrap_or_else(|| "Request closed".into());
                    let _ = send(&mut send_s, &reply).await;
                }
                Ok(Request::Today { key }) => {
                    let reply = self.today(&conn, key).await;
                    let _ = send(&mut send_s, &reply).await;
                }
                Ok(Request::Look { question }) => {
                    let reply = self.look(&conn, question).await;
                    let _ = send(&mut send_s, &reply).await;
                }
                _ => {}
            }
        }
        if let Some(counter) = &self.counter {
            let mut active = counter.active.lock().await;
            if active.as_ref().is_some_and(|c| c.stable_id() == conn.stable_id()) {
                active.take();
                let _ = tx.send(Event::Gone { phone });
            }
        } else {
            self.phones.lock().await.retain(|(_, c)| c.stable_id() != conn.stable_id());
            let _ = tx.send(Event::Gone { phone });
        }
    }

    /// Asks the phone that connected last, and waits for the owner's answer.
    pub async fn ask(&self, title: &str, detail: &str) -> Result<Asked, LinkError> {
        let (phone, conn) = self.phones.lock().await.last().cloned().ok_or(LinkError::NoPhone)?;
        let id = self.next_ask.fetch_add(1, Ordering::Relaxed);
        let started = Instant::now();
        let (mut send_s, mut recv_s) = conn.open_bi().await.map_err(lost)?;
        send(&mut send_s, &Ask { id, title: title.to_string(), detail: detail.to_string() }).await?;
        let answer: Answer = match receive(&mut recv_s, ANSWER_TIME).await {
            Err(LinkError::Lost(why)) if why == "no reply" => return Err(LinkError::NoAnswer),
            other => other?,
        };
        if answer.id != id {
            return Err(lost("the answer was for another question"));
        }
        Ok(Asked { phone, approved: answer.approve, took: started.elapsed(), route: route_of(&conn).0 })
    }

    pub async fn close(&self) {
        self.endpoint.close().await;
    }
}

/// How a ping from the phone went.
#[derive(Clone, Debug, PartialEq)]
pub struct Pinged {
    /// From sending the ping to the reply arriving.
    pub took: Duration,
    pub route: Route,
    /// The connection's own round-trip estimate on that route.
    pub rtt: Option<Duration>,
}

/// A question from the counter waiting on the phone for the owner's answer.
pub struct IncomingAsk {
    pub ask: Ask,
    reply: SendStream,
}

impl IncomingAsk {
    pub async fn answer(mut self, approve: bool) -> Result<(), LinkError> {
        send(&mut self.reply, &Answer { id: self.ask.id, approve }).await
    }
}

/// The phone's side: it connects with the invitation, pings, and answers questions.
pub struct Phone {
    endpoint: Endpoint,
    conn: Connection,
    pub shop: String,
    pub check: Option<String>,
    saved_addr: EndpointAddr,
    pub demo: bool,
    pub push: bool,
    /// The shop PC can look up older bills and products (not before 1.0.26).
    pub books: bool,
    /// It can say who owes, and record a reminder (not before 1.0.29).
    pub dues: bool,
    /// Stitching orders and measuring (not before 1.0.32).
    pub stitching: bool,
    n: AtomicU32,
}

impl Phone {
    pub async fn connect(invite: &Invite, phone: &str, net: Net) -> Result<Phone, LinkError> {
        let net = if invite.addr.relay_urls().next().is_none() { Net::LocalOnly } else { net };
        let endpoint = link_builder(net, false).bind().await.map_err(|e| LinkError::Start(e.to_string()))?;
        Self::open(endpoint, invite, phone, false).await
    }

    /// The phone stores this opaque record encrypted. Discard the one-time invitation code.
    pub fn pairing(&self) -> Option<Vec<u8>> {
        self.check.as_ref()?;
        let mut bytes = self.endpoint.secret_key().to_bytes().to_vec();
        let public = Invite { addr: self.saved_addr.clone(), code: String::new(), shop: self.shop.clone() };
        bytes.extend_from_slice(public.to_text().as_bytes());
        Some(bytes)
    }

    pub async fn reconnect(record: &[u8], phone: &str) -> Result<Phone, LinkError> {
        Self::reconnect_with(record, phone, link_builder(Net::Internet, false)).await
    }

    async fn reconnect_with(record: &[u8], phone: &str, builder: Builder) -> Result<Phone, LinkError> {
        let (secret, text) = record.split_at_checked(32).ok_or(LinkError::NotAnInvite)?;
        let invite = Invite::from_text(std::str::from_utf8(text).map_err(|_| LinkError::NotAnInvite)?)?;
        // Records from local-only releases have no relay hint. The saved
        // shop ID is sufficient to look up its current relay after an upgrade.
        if !invite.code.is_empty() { return Err(LinkError::NotAnInvite); }
        let key = iroh::SecretKey::from_bytes(secret.try_into().unwrap());
        let endpoint = builder.secret_key(key).bind().await.map_err(|e| LinkError::Start(e.to_string()))?;
        Self::open(endpoint, &invite, phone, true).await
    }

    async fn open(endpoint: Endpoint, invite: &Invite, phone: &str, resume: bool) -> Result<Phone, LinkError> {
        let timeout = if resume { Duration::from_secs(15) } else { CONNECT_TIME };
        let conn = tokio::time::timeout(timeout, endpoint.connect(invite.addr.clone(), ALPN))
            .await
            .map_err(|_| LinkError::Unreachable("connection timed out".into()))?
            .map_err(|e| LinkError::Unreachable(e.to_string()))?;
        let (mut send_s, mut recv_s) = conn.open_bi().await.map_err(lost)?;
        send(&mut send_s, &Request::Hello { code: invite.code.clone(), phone: phone.to_string(), counter: true, remember: true, reviews: true }).await?;
        match receive(&mut recv_s, REPLY_TIME).await? {
            Reply::Welcome { shop, counter, demo, push, books, dues, stitching } => {
                if resume && !counter { return Err(lost("wrong counter")); }
                let check = counter.then(|| check_number(conn.remote_id(), endpoint.id()));
                Ok(Phone { endpoint, conn, shop, check, demo, push, books, dues, stitching, saved_addr: invite.addr.clone(), n: AtomicU32::new(0) })
            }
            Reply::Refused { why } => Err(LinkError::Refused(why)),
            Reply::Pong { .. } => Err(lost("an unexpected reply")),
        }
    }

    pub async fn ping(&self) -> Result<Pinged, LinkError> {
        let n = self.n.fetch_add(1, Ordering::Relaxed) + 1;
        let started = Instant::now();
        let (mut send_s, mut recv_s) = self.conn.open_bi().await.map_err(lost)?;
        send(&mut send_s, &Request::Ping { n }).await?;
        match receive(&mut recv_s, REPLY_TIME).await? {
            Reply::Pong { n: back } if back == n => {
                let took = started.elapsed();
                let (route, rtt) = route_of(&self.conn);
                Ok(Pinged { took, route, rtt })
            }
            _ => Err(lost("an unexpected reply")),
        }
    }

    pub async fn alerts(&self, subscription: Option<Subscription>) -> Result<bool, LinkError> {
        let (mut out, mut input) = self.conn.open_bi().await.map_err(lost)?;
        send(&mut out, &Request::Alerts { subscription }).await?;
        receive(&mut input, REPLY_TIME).await
    }

    /// Tells the shop PC a dues reminder was sent; whether it was recorded. Safe to say again.
    pub async fn reminded(&self, key: String) -> Result<bool, LinkError> {
        let (mut out, mut input) = self.conn.open_bi().await.map_err(lost)?;
        send(&mut out, &Request::Reminded { key }).await?;
        receive(&mut input, REPLY_TIME).await
    }

    /// Saves a measuring or a garment on the shop PC. Safe to say again.
    pub async fn stitch(&self, change: stitching::Change) -> Result<stitching::Saved, LinkError> {
        let (mut out, mut input) = self.conn.open_bi().await.map_err(lost)?;
        send(&mut out, &Request::Stitch { change }).await?;
        receive(&mut input, REPLY_TIME).await
    }

    pub async fn review(&self, version: String, action: ReviewAction) -> Result<String, LinkError> {
        let (mut out, mut input) = self.conn.open_bi().await.map_err(lost)?;
        send(&mut out, &Request::Review { version, action }).await?;
        receive(&mut input, REPLY_TIME).await
    }

    pub async fn today(&self, key: Option<String>) -> Result<Today, LinkError> {
        let (mut out, mut input) = self.conn.open_bi().await.map_err(lost)?;
        send(&mut out, &Request::Today { key }).await?;
        let bytes = tokio::time::timeout(REPLY_TIME, input.read_to_end(MAX_BILL)).await.map_err(lost)?.map_err(lost)?;
        serde_json::from_slice::<Option<Today>>(&bytes).map_err(lost)?.ok_or_else(|| lost("bills unavailable"))
    }

    /// Looks something up in the shop. `None` when it could not be read or the phone was
    /// removed meanwhile.
    pub async fn look(&self, question: books::Question) -> Result<Option<books::Found>, LinkError> {
        let (mut out, mut input) = self.conn.open_bi().await.map_err(lost)?;
        send(&mut out, &Request::Look { question }).await?;
        let bytes = tokio::time::timeout(LOOK_TIME, input.read_to_end(MAX_BILL)).await.map_err(lost)?.map_err(lost)?;
        serde_json::from_slice(&bytes).map_err(lost)
    }

    pub async fn next_bill(&self) -> Result<LiveBill, LinkError> {
        let mut stream = self.conn.accept_uni().await.map_err(lost)?;
        let bytes = tokio::time::timeout(REPLY_TIME, stream.read_to_end(MAX_BILL)).await.map_err(lost)?.map_err(lost)?;
        serde_json::from_slice(&bytes).map_err(lost)
    }

    /// Waits for the next question from the counter.
    pub async fn next_ask(&self) -> Result<IncomingAsk, LinkError> {
        let (reply, mut recv_s) = self.conn.accept_bi().await.map_err(lost)?;
        let ask: Ask = receive(&mut recv_s, REPLY_TIME).await?;
        Ok(IncomingAsk { ask, reply })
    }

    pub fn route(&self) -> (Route, Option<Duration>) {
        route_of(&self.conn)
    }

    pub async fn close(&self) {
        self.conn.close(0u32.into(), b"bye");
        self.endpoint.close().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invitation_reads_back_and_nothing_else_is_one() {
        let addr = EndpointAddr::new(iroh::SecretKey::generate().public()).with_ip_addr("192.168.1.20:4433".parse().unwrap());
        let invite = Invite { shop: "Demo Silks".into(), addr, code: one_time_code().unwrap() };
        let text = invite.to_text();
        assert!(text.starts_with("LR1.") && text.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '.'), "capitals and digits, which QR codes hold most compactly: {text}");
        assert_eq!(Invite::from_text(&format!(" {text}\n")).unwrap(), invite);
        assert!(matches!(Invite::from_text("upi://pay?pa=shop@bank"), Err(LinkError::NotAnInvite)));
        assert!(matches!(Invite::from_text("LR1.notbase32!!"), Err(LinkError::NotAnInvite)));
        assert!(matches!(Invite::from_text(&text[..text.len() - 3]), Err(LinkError::NotAnInvite)), "a cut-off code is refused");

        // A PC with a relay and many addresses: the relay and three addresses, IPv4 first,
        // and still a small code.
        let mut addr = EndpointAddr::new(iroh::SecretKey::generate().public()).with_relay_url("https://aps1-1.relay.n0.iroh.link./".parse().unwrap());
        for a in ["[fe80::1c2b:3a4d:5e6f:7081]:51234", "192.168.1.20:51234", "[2409:4042:2d10::1]:51234", "10.0.0.5:51234", "172.17.0.1:51234"] {
            addr = addr.with_ip_addr(a.parse().unwrap());
        }
        let big = Invite { shop: "Shop PC (DESKTOP-7Q2KD1M)".into(), addr, code: one_time_code().unwrap() };
        let back = Invite::from_text(&big.to_text()).unwrap();
        assert_eq!(back.addr.relay_urls().count(), 1);
        assert_eq!(back.addr.ip_addrs().filter(|a| a.is_ipv4()).count(), 3);
        // A version 9 QR code (53 dots across) holds 230 capitals and digits at medium error
        // correction: about 5 screen pixels a dot at 300 pixels wide.
        assert!(big.to_text().len() <= 230, "{} characters", big.to_text().len());
        assert_eq!(back.addr.relay_urls().next().map(|u| u.to_string()).as_deref(), Some("https://aps1-1.relay.n0.iroh.link./"));
        assert_eq!((back.shop, back.code, back.addr.id), (big.shop, big.code, big.addr.id));
    }

    #[test]
    fn local_addresses_are_the_same_network() {
        for ip in ["192.168.1.5", "10.0.0.2", "172.16.4.1", "169.254.1.1", "127.0.0.1", "100.64.0.1", "fe80::1", "fd12::1", "::1"] {
            assert!(is_local(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["49.36.10.1", "2409:4042::1"] {
            assert!(!is_local(ip.parse().unwrap()), "{ip}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn counter_is_single_use_and_silent_until_the_pc_grants_access() {
        let (shop, mut events) = Shop::start_counter("Demo", true, None, Net::LocalOnly).await.unwrap();
        let invite = shop.invite().await;
        let mut wrong = invite.clone();
        wrong.code.clear();
        assert!(matches!(Phone::connect(&wrong, "Other", Net::LocalOnly).await, Err(LinkError::Refused(_))));
        assert!(matches!(events.recv().await, Some(Event::Refused { .. })));
        let phone = Phone::connect(&invite, "Reader", Net::LocalOnly).await.unwrap();
        let Some(Event::Check { number, .. }) = events.recv().await else { panic!("missing check") };
        assert_eq!(number.len(), 6);
        assert_eq!(phone.check.as_ref(), Some(&number));
        assert!(phone.demo);
        assert!(tokio::time::timeout(Duration::from_millis(100), phone.next_bill()).await.is_err());
        assert!(matches!(Phone::connect(&invite, "Other", Net::LocalOnly).await, Err(LinkError::Refused(_))));
        assert!(matches!(shop.ask("Test", "Test").await, Err(LinkError::NoPhone)));
        shop.on_today(|key| Some(Today {
            bill: key.map(|number| LiveBill { state: number, ..Default::default() }),
            ..Default::default()
        }));
        shop.publish(LiveBill { state: "Ready".into(), ..Default::default() });
        assert!(phone.today(None).await.is_err());
        let _ = phone.next_bill().await.unwrap();
        shop.remember(*phone.endpoint.id().as_bytes());
        assert_eq!(phone.today(None).await.unwrap(), Today::default());
        assert_eq!(phone.today(Some("Receipt".into())).await.unwrap().bill.unwrap().state, "Receipt");
        shop.publish(LiveBill { state: SIGNED_OUT.into(), ..Default::default() });
        assert!(phone.today(None).await.is_ok(), "nobody is signed in on the PC");
        assert_eq!(phone.next_bill().await.unwrap().state, SIGNED_OUT);
        let line = LiveLine { selling: "₹450".into(), floor: "₹460".into(), margin: "8%".into(), below: true, service: false, name: "Cotton kurti".into(), detail: "Blue".into(), qty: "2".into(), price: "₹500".into(), discount: "10%".into(), amount: "₹900".into(), note: "".into() };
        let bill = LiveBill { held: 1, margin: "8%".into(), lines: vec![line; 600], state: "Live".into(), ..Default::default() };
        for next in [bill, LiveBill::default()] {
            shop.publish(next.clone());
            let received = tokio::time::timeout(Duration::from_secs(5), phone.next_bill()).await.unwrap().unwrap();
            assert_eq!(received, next);
            shop.publish(next);
            assert!(tokio::time::timeout(Duration::from_millis(100), phone.next_bill()).await.is_err());
        }
        shop.close().await;
        assert!(tokio::time::timeout(Duration::from_secs(3), phone.next_bill()).await.unwrap().is_err());
        phone.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn lookups_answer_only_the_paired_phone() {
        use crate::books::{Days, Found, Question, SharedBill};
        let (shop, mut events) = Shop::start_counter("Demo", true, None, Net::LocalOnly).await.unwrap();
        let phone = Phone::connect(&shop.invite().await, "Reader", Net::LocalOnly).await.unwrap();
        let Some(Event::Check { key, .. }) = events.recv().await else { panic!() };
        assert!(phone.books);
        let pdf: Vec<u8> = (0..200_000u32).map(|n| n as u8).collect();
        let bill = SharedBill { file: "B1.pdf".into(), words: "Bill B1".into(), phone: "919800000000".into(), pdf };
        let answer = Found::Share(bill);
        let sent = answer.clone();
        shop.on_look(move |q| match q {
            Question::Share { key } if key == "bill/B1" => Some(sent.clone()),
            _ => Some(Found::Nothing),
        });
        let share = || Question::Share { key: "bill/B1".into() };
        assert_eq!(phone.look(share()).await.unwrap(), None, "not before the PC has let the phone in");
        shop.remember(key);
        shop.publish(LiveBill { state: "Ready".into(), ..Default::default() });
        assert_eq!(phone.look(share()).await.unwrap(), Some(answer), "a PDF arrives whole");
        let range = Days::Range { from: "2026-12-01".into(), to: "2026-12-20".into() };
        assert_eq!(phone.look(Question::Bills { days: range, search: String::new(), older: None }).await.unwrap(), Some(Found::Nothing));
        shop.publish(LiveBill { state: SIGNED_OUT.into(), ..Default::default() });
        assert!(phone.look(share()).await.unwrap().is_some(), "nobody is signed in on the PC");
        phone.close().await;
        shop.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_reminder_is_recorded_only_for_the_paired_phone() {
        let (shop, mut events) = Shop::start_counter("Demo", true, None, Net::LocalOnly).await.unwrap();
        let phone = Phone::connect(&shop.invite().await, "Reader", Net::LocalOnly).await.unwrap();
        let Some(Event::Check { key, .. }) = events.recv().await else { panic!() };
        assert!(phone.dues);
        shop.on_reminded(|customer, tx| { let _ = tx.send(customer == "7"); });
        assert!(!phone.reminded("7".into()).await.unwrap(), "not before the PC has let the phone in");
        shop.remember(key);
        assert!(!phone.reminded("7".into()).await.unwrap(), "not before the counter shows anything");
        shop.publish(LiveBill { state: "Ready".into(), ..Default::default() });
        assert!(phone.reminded("7".into()).await.unwrap(), "on the shop's own network too");
        assert!(!phone.reminded("8".into()).await.unwrap(), "the PC says no");
        shop.publish(LiveBill { state: SIGNED_OUT.into(), ..Default::default() });
        assert!(phone.reminded("7".into()).await.unwrap(), "nobody is signed in on the PC");
        phone.close().await;
        shop.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn measurements_are_saved_only_for_the_paired_phone() {
        use crate::stitching::{Change, Saved};
        let (shop, mut events) = Shop::start_counter("Demo", true, None, Net::LocalOnly).await.unwrap();
        let phone = Phone::connect(&shop.invite().await, "Reader", Net::LocalOnly).await.unwrap();
        let Some(Event::Check { key, .. }) = events.recv().await else { panic!() };
        assert!(phone.stitching);
        shop.on_stitch(|change, tx| {
            let Change::MeasureJob { order, taken, .. } = change else { panic!() };
            let _ = tx.send(Saved { ok: true, why: taken[0].1.clone(), key: order });
        });
        let change = || Change::MeasureJob { order: "7".into(), job: "1".into(), shown: vec![], taken: vec![("Length".into(), "42½".into())] };
        assert_eq!(phone.stitch(change()).await.unwrap(), Saved::default(), "not before the PC has let the phone in");
        shop.remember(key);
        shop.publish(LiveBill { state: SIGNED_OUT.into(), ..Default::default() });
        assert_eq!(phone.stitch(change()).await.unwrap(), Saved { ok: true, why: "42½".into(), key: "7".into() }, "nobody is signed in on the PC");
        phone.close().await;
        shop.close().await;
    }

    /// Old and new, both ways round: a flag missing in the welcome is no, and a question this
    /// PC does not know fails alone, without ending the link.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_older_pc_or_phone_keeps_its_link() {
        let old = r#"{"t":"welcome","shop":"Demo","counter":true,"demo":false,"push":true,"books":true}"#;
        assert!(matches!(serde_json::from_str(old).unwrap(), Reply::Welcome { books: true, dues: false, stitching: false, .. }));
        // An older phone reads only the fields it knows.
        #[derive(Deserialize)]
        #[serde(tag = "t", rename_all = "snake_case")]
        enum OldReply { Welcome { shop: String, #[serde(default)] books: bool } }
        let new = serde_json::to_string(&Reply::Welcome { shop: "Demo".into(), counter: true, demo: false, push: false, books: true, dues: true, stitching: true }).unwrap();
        let OldReply::Welcome { shop, books } = serde_json::from_str(&new).unwrap();
        assert!(shop == "Demo" && books);

        let (shop, mut events) = Shop::start_counter("Demo", true, None, Net::LocalOnly).await.unwrap();
        let phone = Phone::connect(&shop.invite().await, "Reader", Net::LocalOnly).await.unwrap();
        let Some(Event::Check { key, .. }) = events.recv().await else { panic!() };
        shop.remember(key);
        shop.publish(LiveBill { state: "Ready".into(), ..Default::default() });
        for unknown in [r#"{"t":"look","question":{"q":"from_next_year"}}"#, r#"{"t":"from_next_year"}"#] {
            let (mut out, mut input) = phone.conn.open_bi().await.unwrap();
            out.write_all(unknown.as_bytes()).await.unwrap();
            out.finish().unwrap();
            assert!(receive::<bool>(&mut input, REPLY_TIME).await.is_err(), "no answer to {unknown}");
        }
        phone.ping().await.expect("the link is still there");
        phone.close().await;
        shop.close().await;
    }

    #[test]
    fn a_reminder_shows_no_number_or_words_in_a_log() {
        use crate::books::{Found, Reminder};
        let r = Found::Reminder(Reminder { phone: "919800000000".into(), words: "Namaste Asha".into() });
        let shown = format!("{r:?}");
        assert!(!shown.contains("9800000000") && !shown.contains("Asha"), "{shown}");
    }

    #[tokio::test]
    async fn reviews_require_the_paired_key_and_the_exact_open_version() {
        let (shop, mut events) = Shop::start_counter("Demo", true, None, Net::LocalOnly).await.unwrap();
        let phone = Phone::connect(&shop.invite().await, "Reader", Net::LocalOnly).await.unwrap();
        let Some(Event::Check { key, .. }) = events.recv().await else { panic!() };
        let action = ReviewAction::Approve { reason: "Price match".into() };
        let expected = action.clone();
        shop.on_review(move |v, a, tx| {
            assert_eq!(v, "v1");
            assert_eq!(a, expected);
            tx.send("OK".into()).unwrap();
        });
        let request = LiveBill { review: Some(Review { version: "v1".into(), ..Default::default() }), ..Default::default() };
        shop.publish(request.clone());
        assert_eq!(phone.next_bill().await.unwrap(), request);
        assert_eq!(phone.review("v1".into(), action.clone()).await.unwrap(), "Request closed");
        shop.remember(key);
        assert_eq!(phone.review("v0".into(), action.clone()).await.unwrap(), "Request closed");
        assert_eq!(phone.review("v1".into(), action.clone()).await.unwrap(), "OK");
        shop.publish(LiveBill::default());
        assert_eq!(phone.review("v1".into(), action).await.unwrap(), "Request closed");
        phone.close().await;
        shop.close().await;
    }

    #[tokio::test]
    async fn restart_waits_for_the_original_listener_port() {
        let held = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        let port = held.local_addr().unwrap().port();
        let keys = CounterKeys { secret: iroh::SecretKey::generate().to_bytes(), phone: [1; 32], port };
        let release = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            drop(held);
        });
        let (shop, _) = Shop::start_counter("Demo", true, Some(keys), Net::LocalOnly).await.unwrap();
        release.await.unwrap();
        assert_eq!(shop.keys([1; 32]).unwrap().port, port);
        shop.close().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn only_the_paired_phone_returns_after_a_desktop_restart() {
        let (shop, mut events) = Shop::start_counter("Demo", true, None, Net::LocalOnly).await.unwrap();
        let invite = shop.invite().await;
        let phone = Phone::connect(&invite, "Reader", Net::LocalOnly).await.unwrap();
        let Some(Event::Check { key, .. }) = events.recv().await else { panic!("expected check") };
        let keys = shop.keys(key).unwrap();
        shop.remember(key);
        let saved = phone.pairing().unwrap();
        let address = Invite::from_text(std::str::from_utf8(&saved[32..]).unwrap()).unwrap();
        assert!(address.code.is_empty());
        assert!(Phone::connect(&invite, "Reader", Net::LocalOnly).await.is_err());
        phone.close().await;
        shop.close().await;
        drop(shop);

        let (shop, mut events) = Shop::start_counter("Demo", true, Some(keys), Net::LocalOnly).await.unwrap();
        assert!(Phone::connect(&address, "Reader", Net::LocalOnly).await.is_err());
        assert!(matches!(events.recv().await, Some(Event::Refused { .. })));
        let old = Phone::reconnect_with(&saved, "Reader", link_builder(Net::LocalOnly, false)).await.unwrap();
        assert!(matches!(events.recv().await, Some(Event::Connected { .. })));
        for _ in 0..2 {
            let phone = Phone::reconnect_with(&saved, "Reader", link_builder(Net::LocalOnly, false)).await.unwrap();
            assert!(matches!(events.recv().await, Some(Event::Connected { .. })));
            assert!(tokio::time::timeout(Duration::from_millis(100), phone.next_bill()).await.is_err());
            assert!(old.ping().await.is_err());
            let bill = LiveBill { state: "Ready".into(), ..Default::default() };
            shop.publish(bill.clone());
            assert_eq!(phone.next_bill().await.unwrap(), bill);
            phone.close().await;
            assert!(matches!(events.recv().await, Some(Event::Gone { .. })));
        }
        shop.close().await;
    }

    #[tokio::test]
    async fn saved_counter_can_move_without_changing_the_pairing() {
        use iroh::address_lookup::memory::MemoryLookup;
        let (shop, mut events) = Shop::start_counter("Demo", true, None, Net::LocalOnly).await.unwrap();
        let invite = shop.invite().await;
        let phone = Phone::connect(&invite, "Owner", Net::LocalOnly).await.unwrap();
        let Some(Event::Check { key, .. }) = events.recv().await else { panic!() };
        shop.remember(key);
        let mut saved = phone.pairing().unwrap();
        phone.close().await;
        assert!(matches!(events.recv().await, Some(Event::Gone { .. })));
        let lookup = MemoryLookup::new();
        lookup.add_endpoint_info(invite.addr.clone());
        let local = || link_builder(Net::LocalOnly, false).address_lookup(lookup.clone());
        // Keep the key but remove all usable routes from the old saved address.
        let mut old = Invite { addr: EndpointAddr::new(invite.addr.id), shop: invite.shop, code: String::new() };
        saved.truncate(32);
        saved.extend_from_slice(old.to_text().as_bytes());
        let phone = Phone::reconnect_with(&saved, "Owner", local()).await.unwrap();
        assert!(matches!(events.recv().await, Some(Event::Connected { .. })));
        shop.publish(LiveBill { state: "Ready".into(), ..Default::default() });
        assert_eq!(phone.next_bill().await.unwrap().state, "Ready");
        phone.close().await;
        old.code = invite.code;
        saved.truncate(32);
        saved.extend_from_slice(old.to_text().as_bytes());
        assert!(matches!(Phone::reconnect_with(&saved, "Owner", local()).await, Err(LinkError::NotAnInvite)));
        shop.close().await;
    }

    #[tokio::test]
    async fn stopping_sharing_cuts_off_a_paired_session_and_preserves_local_reconnect() {
        let (shop, mut events) = Shop::start_counter("Demo", true, None, Net::LocalOnly).await.unwrap();
        let invite = shop.invite().await;
        assert!(invite.addr.relay_urls().next().is_none());
        let phone = Phone::connect(&invite, "Owner", Net::LocalOnly).await.unwrap();
        let Some(Event::Check { key, .. }) = events.recv().await else { panic!() };
        shop.remember(key);
        let keys = shop.keys(key).unwrap();
        let saved = phone.pairing().unwrap();
        shop.publish(LiveBill { state: "Ready".into(), ..Default::default() });
        assert_eq!(phone.next_bill().await.unwrap().state, "Ready");
        shop.stop_sharing();
        assert!(phone.ping().await.is_err());
        shop.close().await;
        drop(shop);
        let (shop, mut events) = Shop::start_counter("Demo", true, Some(keys), Net::LocalOnly).await.unwrap();
        let phone = Phone::reconnect_with(&saved, "Owner", link_builder(Net::LocalOnly, false)).await.unwrap();
        assert!(matches!(events.recv().await, Some(Event::Connected { route: Route::SameNetwork, .. })));
        phone.close().await;
        shop.close().await;
    }

    // Explicit opt-in. Only ephemeral peers and synthetic bills contact the public service.
    #[tokio::test(flavor = "multi_thread")]
    #[ignore = "requires public iroh relays"]
    async fn remote_counter_round_trip() {
        tokio::time::timeout(Duration::from_secs(90), async {
            let (shop, mut events) = Shop::start_counter("Demo", true, None, Net::Internet).await.unwrap();
            // As scanned right after Link phone, by a phone on mobile data (2026-12-27: the code
            // was made before the PC knew its relay, so it only worked on the shop's Wi-Fi).
            let mut invite = Invite::from_text(&shop.invite().await.to_text()).unwrap();
            assert!(invite.addr.relay_urls().next().is_some(), "the code carries the relay");
            let away: Vec<_> = invite.addr.ip_addrs().copied().collect();
            for ip in away { invite.addr.addrs.remove(&TransportAddr::Ip(ip)); }
            let phone = Phone::connect(&invite, "Owner", Net::Internet).await.unwrap();
            let Some(Event::Check { key, .. }) = events.recv().await else { panic!() };
            shop.remember(key);
            let mut saved = phone.pairing().unwrap();
            phone.close().await;
            assert!(matches!(events.recv().await, Some(Event::Gone { .. })));
            shop.on_today(|_| Some(Today::default()));
            shop.on_subscription(|_, tx| { let _ = tx.send(true); });
            shop.on_review(|v, action, result| {
                assert_eq!(v, "current");
                assert!(matches!(action, ReviewAction::Approve { .. }));
                let _ = result.send("OK".into());
            });
            for discovery in [false, true] {
                if discovery {
                    // Simulate an existing local pairing. No usable IP or cached relay.
                    let old = Invite { shop: "Demo".into(), addr: EndpointAddr::new(invite.addr.id), code: String::new() };
                    saved.truncate(32);
                    saved.extend_from_slice(old.to_text().as_bytes());
                }
                // No UDP path on the phone, even though both endpoints run here.
                let builder = link_builder(Net::Internet, false).clear_ip_transports();
                let phone = Phone::reconnect_with(&saved, "Owner", builder).await.unwrap();
                assert!(matches!(events.recv().await, Some(Event::Connected { .. })));
                assert_eq!(phone.ping().await.unwrap().route, Route::Relay);
                assert!(matches!(events.recv().await, Some(Event::Pinged { .. })));
                let bill = LiveBill { state: "Held".into(), review: Some(Review { version: "current".into(), ..Default::default() }), ..Default::default() };
                shop.publish(bill.clone());
                assert_eq!(phone.next_bill().await.unwrap(), bill);
                assert!(phone.today(None).await.is_ok());
                let registration = Subscription { endpoint: "test".into(), public_key: String::new(), auth: String::new() };
                assert!(phone.alerts(Some(registration.clone())).await.unwrap());
                assert!(phone.alerts(None).await.unwrap());
                let approve = ReviewAction::Approve { reason: "Price match".into() };
                assert_eq!(phone.review("old".into(), approve.clone()).await.unwrap(), "Request closed");
                assert_eq!(phone.review("current".into(), approve).await.unwrap(), "OK");
                shop.publish(LiveBill { state: SIGNED_OUT.into(), ..Default::default() });
                assert_eq!(phone.next_bill().await.unwrap().state, SIGNED_OUT);
                assert!(phone.today(None).await.is_ok());
                assert!(phone.alerts(Some(registration)).await.unwrap());
                phone.close().await;
                assert!(matches!(events.recv().await, Some(Event::Gone { .. })));
            }
            shop.close().await;
        }).await.unwrap();
    }

    /// The whole link on this computer: the right code gets in, pings come back, a question
    /// is answered; a wrong code is refused.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_phone_with_the_code_connects_pings_and_answers() {
        let (shop, mut events) = Shop::start("Demo Silks", Net::LocalOnly, false).await.unwrap();
        let mut invite = shop.invite().await;
        assert!(invite.addr.ip_addrs().next().is_some(), "the PC's own addresses are in the invitation");
        // Use loopback so a host with a public IPv6 address still exercises the local route.
        let port = shop.endpoint.bound_sockets().into_iter().find(|a| a.is_ipv4()).unwrap().port();
        invite.addr = EndpointAddr::new(invite.addr.id).with_ip_addr(([127, 0, 0, 1], port).into());

        let mut wrong = invite.clone();
        wrong.code = "not-the-code".into();
        let refused = Phone::connect(&wrong, "Stranger", Net::LocalOnly).await;
        assert!(matches!(&refused, Err(LinkError::Refused(why)) if why.contains("not the one")), "{:?}", refused.err());
        assert!(matches!(events.recv().await, Some(Event::Refused { why }) if why.starts_with("Stranger")));

        let phone = Phone::connect(&invite, "Pixel 8", Net::LocalOnly).await.unwrap();
        assert_eq!(phone.shop, "Demo Silks");
        assert!(matches!(events.recv().await, Some(Event::Connected { phone, .. }) if phone == "Pixel 8"));

        assert!(phone.today(None).await.is_err());
        let p = phone.ping().await.unwrap();
        assert!(p.took < Duration::from_secs(5));
        assert!(matches!(p.route, Route::SameNetwork | Route::Finding), "{:?}", p.route);
        assert!(matches!(events.recv().await, Some(Event::Pinged { n: 1, .. })));

        let answering = tokio::spawn(async move {
            let incoming = phone.next_ask().await.unwrap();
            assert_eq!((incoming.ask.title.as_str(), incoming.ask.detail.as_str()), ("₹200 off", "Bill 1042"));
            incoming.answer(true).await.unwrap();
            phone
        });
        let asked = shop.ask("₹200 off", "Bill 1042").await.unwrap();
        assert!(asked.approved && asked.phone == "Pixel 8");
        let phone = answering.await.unwrap();

        phone.close().await;
        assert!(matches!(events.recv().await, Some(Event::Gone { phone }) if phone == "Pixel 8"));
        assert!(matches!(shop.ask("₹100 off", "Bill 1").await, Err(LinkError::NoPhone)));
        shop.close().await;
    }
}
