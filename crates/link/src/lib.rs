//! The encrypted link between the shop PC and the owner's phone (PRD §24 Phase 5).
//!
//! iroh carries it: a QUIC connection to a device named by its public key. It goes direct
//! when it can (the shop's Wi-Fi, IPv6, or a hole punched through the routers) and otherwise
//! through a relay, which forwards encrypted bytes it cannot read. Nothing in between is run
//! by us, and only a phone holding the shop's invitation can connect.
//!
//! This is the link test (L1 in the phone research): the PC shows an invitation as a QR code,
//! the phone connects with it, and each side measures how long a message takes there and
//! back, and whether it went direct or through the relay. Nothing here reads or changes shop
//! data; pairing for good, with the check number and the owner's PIN, comes with L2.

use std::net::IpAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use iroh::endpoint::{Connection, RecvStream, SendStream, presets};
use iroh::{Endpoint, EndpointAddr, TransportAddr};
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, mpsc};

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

#[derive(Debug, thiserror::Error)]
pub enum LinkError {
    #[error("That is not a Local Retail invitation. Scan the code on the shop PC again.")]
    NotAnInvite,
    #[error("The shop PC did not answer ({0}). Check that it is on and has the link test open.")]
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

async fn bind(net: Net, alpns: Vec<Vec<u8>>, system_roots: bool) -> Result<Endpoint, LinkError> {
    let builder = match net {
        Net::Internet => Endpoint::builder(presets::N0),
        Net::LocalOnly => Endpoint::builder(presets::Minimal),
    };
    let builder = builder.alpns(alpns);
    #[cfg(feature = "system-roots")]
    let builder = if system_roots { builder.ca_tls_config(iroh::tls::CaTlsConfig::system()) } else { builder };
    #[cfg(not(feature = "system-roots"))]
    let _ = system_roots;
    builder.bind().await.map_err(|e| LinkError::Start(e.to_string()))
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

/// What the phone asks the PC, one request to a stream.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Request {
    Hello { code: String, phone: String },
    Ping { n: u32 },
}

/// The PC's reply to a request.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
enum Reply {
    Welcome { shop: String },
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

fn one_time_code() -> String {
    let mut b = [0u8; 12];
    let _ = getrandom::fill(&mut b);
    B64.encode(b)
}

/// What the shop PC's link tells its screen.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Connected { phone: String, route: Route },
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
}

impl Shop {
    /// Starts listening. Events go to the returned receiver until the link is closed.
    pub async fn start(shop: &str, net: Net, system_roots: bool) -> Result<(Arc<Shop>, mpsc::UnboundedReceiver<Event>), LinkError> {
        let endpoint = bind(net, vec![ALPN.to_vec()], system_roots).await?;
        let s = Arc::new(Shop { endpoint, net, shop: shop.to_string(), code: one_time_code(), made: Instant::now(), phones: Arc::default(), next_ask: AtomicU64::new(1) });
        let (tx, rx) = mpsc::unbounded_channel();
        let me = s.clone();
        tokio::spawn(async move {
            while let Some(incoming) = me.endpoint.accept().await {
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

    /// The invitation for the QR code, once the PC knows how it can be reached (on the
    /// internet: its relay; never longer than 10 seconds of waiting).
    pub async fn invite(&self) -> Invite {
        if self.net == Net::Internet {
            let _ = tokio::time::timeout(Duration::from_secs(10), self.endpoint.online()).await;
        }
        Invite { shop: self.shop.clone(), addr: self.endpoint.addr(), code: self.code.clone() }
    }

    /// One phone's connection: its hello, then its pings, until it goes.
    async fn serve(&self, conn: Connection, tx: mpsc::UnboundedSender<Event>) {
        let Ok(Ok((mut send_s, mut recv_s))) = tokio::time::timeout(REPLY_TIME, conn.accept_bi()).await else { return };
        let Ok(Request::Hello { code, phone }) = receive(&mut recv_s, REPLY_TIME).await else { return };
        let why = if code != self.code {
            Some("this code is not the one on the shop PC now")
        } else if self.made.elapsed() > INVITE_LIFE {
            Some("the code on the shop PC is more than 10 minutes old; close the link test and open it again")
        } else {
            None
        };
        if let Some(why) = why {
            let _ = send(&mut send_s, &Reply::Refused { why: why.into() }).await;
            let _ = tx.send(Event::Refused { why: format!("{phone}: {why}") });
            // Give the refusal time to arrive before the connection closes.
            tokio::time::sleep(Duration::from_millis(500)).await;
            conn.close(1u32.into(), b"refused");
            return;
        }
        if send(&mut send_s, &Reply::Welcome { shop: self.shop.clone() }).await.is_err() {
            return;
        }
        self.phones.lock().await.push((phone.clone(), conn.clone()));
        let _ = tx.send(Event::Connected { phone: phone.clone(), route: route_of(&conn).0 });
        while let Ok((mut send_s, mut recv_s)) = conn.accept_bi().await {
            if let Ok(Request::Ping { n }) = receive(&mut recv_s, REPLY_TIME).await {
                let _ = send(&mut send_s, &Reply::Pong { n }).await;
                let (route, rtt) = route_of(&conn);
                let _ = tx.send(Event::Pinged { phone: phone.clone(), n, route, rtt });
            }
        }
        self.phones.lock().await.retain(|(_, c)| c.stable_id() != conn.stable_id());
        let _ = tx.send(Event::Gone { phone });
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
    n: AtomicU32,
}

impl Phone {
    pub async fn connect(invite: &Invite, phone: &str, net: Net) -> Result<Phone, LinkError> {
        let endpoint = bind(net, vec![], false).await?;
        let conn = tokio::time::timeout(CONNECT_TIME, endpoint.connect(invite.addr.clone(), ALPN))
            .await
            .map_err(|_| LinkError::Unreachable("no answer in 30 seconds".into()))?
            .map_err(|e| LinkError::Unreachable(e.to_string()))?;
        let (mut send_s, mut recv_s) = conn.open_bi().await.map_err(lost)?;
        send(&mut send_s, &Request::Hello { code: invite.code.clone(), phone: phone.to_string() }).await?;
        match receive(&mut recv_s, REPLY_TIME).await? {
            Reply::Welcome { shop } => Ok(Phone { endpoint, conn, shop, n: AtomicU32::new(0) }),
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
        let invite = Invite { shop: "Demo Silks".into(), addr, code: one_time_code() };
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
        let big = Invite { shop: "Shop PC (DESKTOP-7Q2KD1M)".into(), addr, code: one_time_code() };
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

    /// The whole link on this computer: the right code gets in, pings come back, a question
    /// is answered; a wrong code is refused.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_phone_with_the_code_connects_pings_and_answers() {
        let (shop, mut events) = Shop::start("Demo Silks", Net::LocalOnly, false).await.unwrap();
        let invite = shop.invite().await;
        assert!(invite.addr.ip_addrs().next().is_some(), "the PC's own addresses are in the invitation");

        let mut wrong = invite.clone();
        wrong.code = "not-the-code".into();
        let refused = Phone::connect(&wrong, "Stranger", Net::LocalOnly).await;
        assert!(matches!(&refused, Err(LinkError::Refused(why)) if why.contains("not the one")), "{:?}", refused.err());
        assert!(matches!(events.recv().await, Some(Event::Refused { why }) if why.starts_with("Stranger")));

        let phone = Phone::connect(&invite, "Pixel 8", Net::LocalOnly).await.unwrap();
        assert_eq!(phone.shop, "Demo Silks");
        assert!(matches!(events.recv().await, Some(Event::Connected { phone, .. }) if phone == "Pixel 8"));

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
