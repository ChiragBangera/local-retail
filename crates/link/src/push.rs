//! A single encrypted Web Push record for the currently actionable approval.
//! The sender accepts no receipts, contact details, approval tokens or arbitrary hosts.
use super::{B64, Review, Subscription};
use base64::Engine;
use ring::{aead, agreement, hkdf, rand::SystemRandom};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::watch;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

fn recipient(sub: &Subscription) -> Option<(Vec<u8>, Vec<u8>)> {
    // Use only ntfy's generated UnifiedPush topics. No user-selected URLs,
    // redirects, ports, credentials, query strings or private network targets.
    let topic = sub
        .endpoint
        .strip_prefix("https://ntfy.sh/up")?
        .strip_suffix("?up=1")?;
    if topic.len() != 12 || !topic.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let key = B64.decode(&sub.public_key).ok()?;
    let auth = B64.decode(&sub.auth).ok()?;
    (key.len() == 65 && key[0] == 4 && auth.len() == 16).then_some((key, auth))
}

fn cipher(secret: &[u8; 32]) -> Option<aead::LessSafeKey> {
    let key = blake3::derive_key("Local Retail phone alert subscription v1", secret);
    Some(aead::LessSafeKey::new(
        aead::UnboundKey::new(&aead::AES_256_GCM, &key).ok()?,
    ))
}

pub fn seal(sub: &Subscription, secret: &[u8; 32]) -> Option<String> {
    // Check the curve point before acknowledging registration.
    encrypt(sub, b"check")?;
    let mut nonce = [0u8; 12];
    getrandom::fill(&mut nonce).ok()?;
    let mut data = serde_json::to_vec(sub).ok()?;
    cipher(secret)?
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(nonce),
            aead::Aad::empty(),
            &mut data,
        )
        .ok()?;
    Some(B64.encode([nonce.as_slice(), &data].concat()))
}

pub fn unseal(record: &str, secret: &[u8; 32]) -> Option<Subscription> {
    let mut data = B64.decode(record).ok()?;
    let (nonce, data) = data.split_at_mut_checked(12)?;
    let plain = cipher(secret)?
        .open_in_place(
            aead::Nonce::try_assume_unique_for_key(nonce).ok()?,
            aead::Aad::empty(),
            data,
        )
        .ok()?;
    serde_json::from_slice(plain).ok()
}

fn expand<const N: usize>(salt: &[u8], input: &[u8], info: &[u8]) -> Option<[u8; N]> {
    struct Length(usize);
    impl hkdf::KeyType for Length {
        fn len(&self) -> usize {
            self.0
        }
    }
    let mut bytes = [0u8; N];
    hkdf::Salt::new(hkdf::HKDF_SHA256, salt)
        .extract(input)
        .expand(&[info], Length(N))
        .ok()?
        .fill(&mut bytes)
        .ok()?;
    Some(bytes)
}

// RFC 8291 §3.4, one final aes128gcm record (RFC 8188).
fn record(
    shared: &[u8],
    auth: &[u8],
    ua: &[u8],
    server: &[u8],
    salt: &[u8],
    text: &[u8],
) -> Option<Vec<u8>> {
    let info = [b"WebPush: info\0".as_slice(), ua, server].concat();
    let ikm = expand::<32>(auth, shared, &info)?;
    let key = expand::<16>(salt, &ikm, b"Content-Encoding: aes128gcm\0")?;
    let nonce = expand::<12>(salt, &ikm, b"Content-Encoding: nonce\0")?;
    let mut body = text.to_vec();
    body.push(2);
    let key = aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_128_GCM, &key).ok()?);
    key.seal_in_place_append_tag(
        aead::Nonce::assume_unique_for_key(nonce),
        aead::Aad::empty(),
        &mut body,
    )
    .ok()?;
    Some([salt, &4096u32.to_be_bytes(), &[65], server, &body].concat())
}

fn encrypt(sub: &Subscription, text: &[u8]) -> Option<Vec<u8>> {
    let (ua, auth) = recipient(sub)?;
    let ephemeral =
        agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &SystemRandom::new())
            .ok()?;
    let public = ephemeral.compute_public_key().ok()?;
    let peer = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, &ua);
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).ok()?;
    agreement::agree_ephemeral(ephemeral, &peer, |shared| {
        record(shared, &auth, &ua, public.as_ref(), &salt, text)
    })
    .ok()?
}

#[derive(Clone, PartialEq, Eq)]
struct Pending {
    id: String,
    until: i64,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Destination {
    pub subscription: Option<Subscription>,
    pending: Option<Pending>,
}

impl Destination {
    pub fn update(&mut self, review: Option<&Review>) -> bool {
        let next = review.map(|r| Pending {
            id: r.alert_id.clone(),
            until: r.expires_at,
        });
        if self.pending == next {
            return false;
        }
        self.pending = next;
        true
    }
}

/// Runs on the existing per-owner network runtime. Coalesce previews, retry
/// transient failures only while current, and abort on revocation or shutdown.
pub async fn deliver(mut changes: watch::Receiver<Destination>) {
    let mut previous: Option<Pending> = None;
    let mut client = None;
    while changes.changed().await.is_ok() {
        let dest = changes.borrow_and_update().clone();
        let Some(sub) = dest.subscription else {
            previous = None;
            continue;
        };
        let old = std::mem::replace(&mut previous, dest.pending.clone());
        let Some(pending) = dest
            .pending
            .or_else(|| old.map(|p| Pending { until: 0, ..p }))
        else {
            continue;
        };
        let timestamp = now_ms();
        let text = format!("LR1:{timestamp}:{}:{}", pending.until, pending.id);
        let Some(body) = encrypt(&sub, text.as_bytes()) else {
            continue;
        };
        if client.is_none() {
            client = reqwest::Client::builder()
                .https_only(true)
                .redirect(reqwest::redirect::Policy::none())
                .timeout(Duration::from_secs(8))
                .build()
                .ok();
        }
        let Some(http) = &client else { continue };
        for delay in [0, 2, 8, 25, 60, 90] {
            if delay > 0 {
                tokio::select! {
                    _ = changes.changed() => {
                        changes.mark_changed();
                        break;
                    }
                    _ = tokio::time::sleep(Duration::from_secs(delay)) => {}
                }
            }
            if changes.has_changed().unwrap_or(true) {
                break;
            }
            let ttl = if pending.until == 0 {
                30
            } else {
                (pending.until - now_ms() / 1000).min(300)
            };
            if ttl <= 0 {
                break;
            }
            let reply = http
                .post(&sub.endpoint)
                .header("Content-Type", "application/octet-stream")
                .header("Content-Encoding", "aes128gcm")
                .header("TTL", ttl.to_string())
                .header("Urgency", "high")
                .body(body.clone())
                .send()
                .await;
            if reply.is_ok_and(|r| !r.status().is_server_error() && r.status().as_u16() != 429) {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    // RFC 8291 Appendix A test data, no real subscriptions.
    const UA: &str =
        "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
    const AUTH: &str = "BTBZMqHH6r4Tts7J_aSIgg";

    #[test]
    fn web_push_matches_published_vector() {
        let decode = |x| B64.decode(x).unwrap();
        let msg = record(&decode("kyrL1jIIOHEzg3sM2ZWRHDRB62YACZhhSlknJ672kSs"), &decode(AUTH), &decode(UA),
            &decode("BP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A8"),
            &decode("DGv6ra1nlYgDCS1FRnbzlw"), &decode("V2hlbiBJIGdyb3cgdXAsIEkgd2FudCB0byBiZSBhIHdhdGVybWVsb24")).unwrap();
        assert_eq!(
            B64.encode(&msg[86..]),
            "8pfeW0KbunFT06SuDKoJH9Ql87S1QUrdirN6GcG7sFz1y1sqLgVi1VhjVkHsUoEsbI_0LpXMuGvnzQ"
        );
    }

    #[test]
    fn only_an_allowed_endpoint_can_be_saved_and_only_for_its_pairing() {
        let mut sub = Subscription {
            endpoint: "https://ntfy.sh/upTEST1234abcd?up=1".into(),
            public_key: UA.into(),
            auth: AUTH.into(),
        };
        let saved = seal(&sub, &[1; 32]).unwrap();
        assert!(!saved.contains("ntfy"));
        assert_eq!(unseal(&saved, &[1; 32]), Some(sub.clone()));
        assert!(unseal(&saved, &[2; 32]).is_none());
        for url in [
            "https://ntfy.sh@localhost/upTEST1234abcd?up=1",
            "https://ntfy.sh/up../../other?up=1",
            "http://ntfy.sh/upTEST1234abcd?up=1",
        ] {
            sub.endpoint = url.into();
            assert!(seal(&sub, &[1; 32]).is_none());
        }
    }

    #[test]
    fn previews_and_holds_do_not_repeat_an_alert() {
        let mut dest = Destination::default();
        let mut review = Review {
            alert_id: "first".into(),
            ..Default::default()
        };
        assert!(dest.update(Some(&review)));
        review.version = "edited".into();
        assert!(!dest.update(Some(&review)));
        review.alert_id = "next".into();
        assert!(dest.update(Some(&review)));
        assert!(dest.update(None));
        assert!(!dest.update(None));
    }
}
