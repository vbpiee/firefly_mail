//! Firefly v3.1 wire format, used by the v3.2 architecture.
use anyhow::{anyhow, bail, ensure, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use chacha20poly1305::{
    aead::{Aead, KeyInit, Payload},
    ChaCha20Poly1305, Nonce,
};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hpke::{
    aead::ChaCha20Poly1305 as HpkeAead, kdf::HkdfSha256, kem::X25519HkdfSha256, Deserializable,
    OpModeR, OpModeS, Serializable,
};
use rand::{rngs::OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const MAX_INT: u64 = 9_007_199_254_740_991;
const DIRECT_MAX: usize = 20 * 1024 * 1024;
const PUBLIC_MAX: usize = 2 * 1024 * 1024;
pub const POW_DIFFICULTY: u8 = 20;
pub const MAX_MAIL_LIFETIME_SECS: u64 = 14 * 86400;
pub const MAX_FUTURE_SKEW_SECS: u64 = 86400;
pub const EXPIRY_GRACE_SECS: u64 = 43200;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PublicIdentity {
    pub pk_fp: String,
    pub ed25519_pk: String,
    pub x25519_pk: String,
    pub nickname: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub enc: String,
    pub ct: String,
}
fn unique_envelopes<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<BTreeMap<String, Envelope>, D::Error> {
    struct Unique;
    impl<'de> serde::de::Visitor<'de> for Unique {
        type Value = BTreeMap<String, Envelope>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("a map with unique recipient fingerprints")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut map: A,
        ) -> std::result::Result<Self::Value, A::Error> {
            let mut out = BTreeMap::new();
            while let Some((key, value)) = map.next_entry()? {
                if out.insert(key, value).is_some() {
                    return Err(serde::de::Error::custom("duplicate envelope key"));
                }
            }
            Ok(out)
        }
    }
    deserializer.deserialize_map(Unique)
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Header {
    pub v: u8,
    pub id_nonce: String,
    pub mail_id: String,
    pub sender_fp: String,
    pub recipient_type: String,
    pub recipient_fps: Vec<String>,
    pub reply_to_id: Option<String>,
    pub subject_preview: String,
    pub tags: Vec<String>,
    pub created_at: u64,
    pub expires_at: u64,
    pub priority: String,
    pub payload_hash: String,
    pub payload_size: u64,
    #[serde(deserialize_with = "unique_envelopes")]
    pub hpke_envelopes: BTreeMap<String, Envelope>,
    pub pow_nonce: String,
    pub signature: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Attachment {
    pub filename: String,
    pub mime_type: String,
    pub size_bytes: u64,
    pub data_b64: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Body {
    pub subject: String,
    pub body_markdown: String,
    pub reply_to_id: Option<String>,
    pub tags: Vec<String>,
    pub attachments: Vec<Attachment>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub v: u8,
    pub target_mail_id: String,
    pub header_hash: String,
    pub receiver_fp: String,
    pub confirmed_at: u64,
    pub expires_at: u64,
    pub signature: String,
}

pub fn jcs<T: Serialize>(v: &T) -> Result<Vec<u8>> {
    Ok(serde_jcs::to_vec(v)?)
}
fn hash(b: &[u8]) -> String {
    hex::encode(Sha256::digest(b))
}
fn raw_hex(s: &str, n: usize) -> Result<Vec<u8>> {
    ensure!(
        s.len() == n * 2
            && s.bytes()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)),
        "invalid lowercase hex"
    );
    Ok(hex::decode(s)?)
}
fn unb64(s: &str, n: usize) -> Result<Vec<u8>> {
    let b = URL_SAFE_NO_PAD.decode(s)?;
    ensure!(
        b.len() == n && URL_SAFE_NO_PAD.encode(&b) == s,
        "invalid base64url length or encoding"
    );
    Ok(b)
}
fn raw_b64(s: &str) -> Result<Vec<u8>> {
    let b = URL_SAFE_NO_PAD.decode(s)?;
    ensure!(URL_SAFE_NO_PAD.encode(&b) == s, "invalid base64url");
    Ok(b)
}
pub fn fingerprint(ed: &[u8; 32], x: &[u8; 32]) -> String {
    let mut h = Sha256::new();
    h.update(b"FF_PK_V3");
    h.update(ed);
    h.update(x);
    hex::encode(h.finalize())
}
impl PublicIdentity {
    pub fn validate(&self) -> Result<([u8; 32], [u8; 32])> {
        let ed: [u8; 32] = unb64(&self.ed25519_pk, 32)?.try_into().unwrap();
        let x: [u8; 32] = unb64(&self.x25519_pk, 32)?.try_into().unwrap();
        VerifyingKey::from_bytes(&ed)?;
        ensure!(
            self.pk_fp == fingerprint(&ed, &x),
            "identity fingerprint mismatch"
        );
        Ok((ed, x))
    }
}
fn without<T: Serialize>(obj: &T, keys: &[&str]) -> Result<Vec<u8>> {
    let mut v = serde_json::to_value(obj)?;
    let m = v
        .as_object_mut()
        .ok_or_else(|| anyhow!("expected object"))?;
    for k in keys {
        m.remove(*k);
    }
    jcs(&v)
}
fn mail_id(sender: &str, created: u64, nonce: &str) -> Result<String> {
    let mut h = Sha256::new();
    h.update(b"FF_ID31\0");
    h.update(raw_hex(sender, 32)?);
    h.update(created.to_be_bytes());
    h.update(raw_hex(nonce, 16)?);
    Ok(hex::encode(h.finalize()))
}
fn wrap_info(h: &Header, receiver: &str) -> Result<Vec<u8>> {
    let mut b = b"FF_WRAP31\0".to_vec();
    b.extend(raw_hex(&h.mail_id, 32)?);
    b.extend(raw_hex(&h.sender_fp, 32)?);
    b.extend(raw_hex(receiver, 32)?);
    Ok(b)
}
fn payload_aad(id: &str) -> Result<Vec<u8>> {
    let mut b = b"FF_PAYLOAD31\0".to_vec();
    b.extend(raw_hex(id, 32)?);
    Ok(b)
}
fn pow_hash(h: &Header) -> Result<[u8; 32]> {
    let mut b = b"FF_POW31\0".to_vec();
    b.extend(without(h, &["pow_nonce", "signature"])?);
    b.push(0);
    b.extend(h.pow_nonce.as_bytes());
    Ok(Sha256::digest(b).into())
}
fn has_pow(hash: &[u8; 32], difficulty: u8) -> bool {
    let d = difficulty as usize;
    d <= 256
        && hash[..d / 8].iter().all(|v| *v == 0)
        && (d % 8 == 0 || hash[d / 8] >> (8 - d % 8) == 0)
}
pub fn meets_pow(h: &Header, difficulty: u8) -> Result<bool> {
    Ok(has_pow(&pow_hash(h)?, difficulty))
}
fn signature_input(h: &Header) -> Result<Vec<u8>> {
    let mut b = b"FF_MAIL_SIG31\0".to_vec();
    b.extend(without(h, &["signature"])?);
    Ok(b)
}
pub fn header_hash(h: &Header) -> Result<String> {
    Ok(hash(&jcs(h)?))
}

/// Verify structure, PoW and sender signature before admitting a wire header.
pub fn verify_header(h: &Header, sender: &PublicIdentity) -> Result<()> {
    let (ed, _) = sender.validate()?;
    ensure!(h.sender_fp == sender.pk_fp, "sender mismatch");
    ensure!(
        h.v == 31
            && h.created_at <= MAX_INT
            && h.expires_at <= MAX_INT
            && h.expires_at > h.created_at
            && h.expires_at - h.created_at <= MAX_MAIL_LIFETIME_SECS,
        "invalid version or lifetime"
    );
    raw_hex(&h.id_nonce, 16)?;
    raw_hex(&h.mail_id, 32)?;
    raw_hex(&h.sender_fp, 32)?;
    raw_hex(&h.payload_hash, 32)?;
    raw_hex(&h.pow_nonce, 8)?;
    ensure!(
        h.mail_id == mail_id(&h.sender_fp, h.created_at, &h.id_nonce)?,
        "mail id mismatch"
    );
    ensure!(
        h.priority == "NORMAL" || h.priority == "URGENT",
        "invalid priority"
    );
    if let Some(id) = &h.reply_to_id {
        raw_hex(id, 32)?;
    }
    match h.recipient_type.as_str() {
        "DIRECT" => {
            ensure!(
                (1..=32).contains(&h.recipient_fps.len())
                    && h.recipient_fps.windows(2).all(|w| w[0] < w[1]),
                "invalid recipients"
            );
            ensure!(
                h.reply_to_id.is_none() && h.subject_preview.is_empty() && h.tags.is_empty(),
                "private metadata exposed"
            );
            ensure!(
                h.hpke_envelopes.len() == h.recipient_fps.len(),
                "invalid envelopes"
            );
            for fp in &h.recipient_fps {
                raw_hex(fp, 32)?;
                let e = h
                    .hpke_envelopes
                    .get(fp)
                    .context("missing recipient envelope")?;
                unb64(&e.enc, 32)?;
                unb64(&e.ct, 48)?;
            }
        }
        "PUBLIC" => ensure!(
            h.recipient_fps.is_empty() && h.hpke_envelopes.is_empty(),
            "invalid public recipients"
        ),
        _ => bail!("invalid recipient type"),
    }
    let max = if h.recipient_type == "DIRECT" {
        DIRECT_MAX
    } else {
        PUBLIC_MAX
    };
    ensure!(
        h.payload_size <= MAX_INT
            && (h.payload_size as usize)
                .checked_add(jcs(h)?.len())
                .is_some_and(|n| n <= max),
        "message too large"
    );
    ensure!(
        has_pow(&pow_hash(h)?, POW_DIFFICULTY),
        "invalid proof of work"
    );
    let sig = Signature::from_slice(&unb64(&h.signature, 64)?)?;
    VerifyingKey::from_bytes(&ed)?.verify_strict(&signature_input(h)?, &sig)?;
    Ok(())
}
pub fn verify_payload(h: &Header, payload: &[u8]) -> Result<()> {
    ensure!(
        payload.len() as u64 == h.payload_size && hash(payload) == h.payload_hash,
        "payload length or hash mismatch"
    );
    ensure!(
        payload.len() >= 21 && &payload[..8] == b"FFMAIL03",
        "invalid payload framing"
    );
    if h.recipient_type == "DIRECT" {
        ensure!(
            payload[8] == 1 && payload.len() >= 37,
            "invalid encrypted payload"
        );
    } else {
        ensure!(
            payload[8] == 2 && payload[9..21] == [0; 12],
            "invalid public payload"
        );
    }
    Ok(())
}
fn validate_body(b: &Body, direct: bool) -> Result<()> {
    if let Some(id) = &b.reply_to_id {
        raw_hex(id, 32)?;
    }
    ensure!(
        !b.body_markdown.is_empty() || !b.attachments.is_empty(),
        "empty message"
    );
    for a in &b.attachments {
        let data = raw_b64(&a.data_b64)?;
        ensure!(
            a.size_bytes <= MAX_INT && data.len() as u64 == a.size_bytes,
            "attachment length mismatch"
        );
        ensure!(
            !a.filename.contains(['/', '\\', '\0']) && a.filename != "." && a.filename != "..",
            "unsafe attachment name"
        );
        let ext = a
            .filename
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        let valid = match ext.as_str() {
            "jpg" | "jpeg" => a.mime_type == "image/jpeg" && data.starts_with(&[0xff, 0xd8, 0xff]),
            "png" => a.mime_type == "image/png" && data.starts_with(b"\x89PNG\r\n\x1a\n"),
            "webp" => {
                a.mime_type == "image/webp"
                    && data.len() >= 12
                    && &data[..4] == b"RIFF"
                    && &data[8..12] == b"WEBP"
            }
            "mp3" => {
                a.mime_type == "audio/mpeg"
                    && (data.starts_with(b"ID3")
                        || (data.len() >= 2 && data[0] == 0xff && data[1] & 0xe0 == 0xe0))
            }
            "ogg" => a.mime_type == "audio/ogg" && data.starts_with(b"OggS"),
            "wav" => {
                a.mime_type == "audio/wav"
                    && data.len() >= 12
                    && &data[..4] == b"RIFF"
                    && &data[8..12] == b"WAVE"
            }
            "m4a" => a.mime_type == "audio/mp4" && data.len() >= 12 && &data[4..8] == b"ftyp",
            "mp4" => {
                direct && a.mime_type == "video/mp4" && data.len() >= 12 && &data[4..8] == b"ftyp"
            }
            "webm" => {
                direct && a.mime_type == "video/webm" && data.starts_with(&[0x1a, 0x45, 0xdf, 0xa3])
            }
            "txt" => {
                a.mime_type == "text/plain"
                    && !data.contains(&0)
                    && std::str::from_utf8(&data).is_ok()
            }
            "md" => {
                a.mime_type == "text/markdown"
                    && !data.contains(&0)
                    && std::str::from_utf8(&data).is_ok()
            }
            _ => false,
        };
        ensure!(valid, "attachment format not allowed");
    }
    Ok(())
}
/// Construct and sign a message. Recipients must be empty for PUBLIC, and 1–32 for DIRECT.
pub fn create_mail(
    sender: &PublicIdentity,
    signing: &SigningKey,
    recipients: &[PublicIdentity],
    body: &Body,
    created_at: u64,
    expires_at: u64,
    priority: &str,
) -> Result<(Header, Vec<u8>)> {
    create_mail_with_pow(sender, signing, recipients, body, created_at, expires_at, priority, POW_DIFFICULTY)
}
pub fn create_mail_with_pow(
    sender: &PublicIdentity,
    signing: &SigningKey,
    recipients: &[PublicIdentity],
    body: &Body,
    created_at: u64,
    expires_at: u64,
    priority: &str,
    difficulty: u8,
) -> Result<(Header, Vec<u8>)> {
    ensure!((POW_DIFFICULTY..=32).contains(&difficulty), "invalid PoW difficulty");
    let (ed, _) = sender.validate()?;
    ensure!(
        signing.verifying_key().to_bytes() == ed,
        "signing key mismatch"
    );
    validate_body(body, !recipients.is_empty())?;
    ensure!(
        created_at <= MAX_INT
            && expires_at <= MAX_INT
            && expires_at > created_at
            && expires_at - created_at <= MAX_MAIL_LIFETIME_SECS,
        "invalid lifetime"
    );
    ensure!(
        priority == "NORMAL" || priority == "URGENT",
        "invalid priority"
    );
    ensure!(recipients.len() <= 32, "too many recipients");
    let mut fps: Vec<String> = recipients.iter().map(|r| r.pk_fp.clone()).collect();
    fps.sort();
    fps.dedup();
    ensure!(fps.len() == recipients.len(), "duplicate recipient");
    for r in recipients {
        r.validate()?;
    }
    let direct = !fps.is_empty();
    let mut id_nonce = [0; 16];
    OsRng.fill_bytes(&mut id_nonce);
    let mut h = Header {
        v: 31,
        id_nonce: hex::encode(id_nonce),
        mail_id: String::new(),
        sender_fp: sender.pk_fp.clone(),
        recipient_type: if direct { "DIRECT" } else { "PUBLIC" }.into(),
        recipient_fps: fps,
        reply_to_id: if direct {
            None
        } else {
            body.reply_to_id.clone()
        },
        subject_preview: if direct {
            String::new()
        } else {
            body.subject.clone()
        },
        tags: if direct { vec![] } else { body.tags.clone() },
        created_at,
        expires_at,
        priority: priority.into(),
        payload_hash: String::new(),
        payload_size: 0,
        hpke_envelopes: BTreeMap::new(),
        pow_nonce: String::new(),
        signature: String::new(),
    };
    h.mail_id = mail_id(&h.sender_fp, created_at, &h.id_nonce)?;
    let mut payload = b"FFMAIL03".to_vec();
    let plain = jcs(body)?;
    if direct {
        let mut cek = [0; 32];
        let mut nonce = [0; 12];
        OsRng.fill_bytes(&mut cek);
        OsRng.fill_bytes(&mut nonce);
        payload.push(1);
        payload.extend(nonce);
        let cipher = ChaCha20Poly1305::new_from_slice(&cek).unwrap();
        payload.extend(
            cipher
                .encrypt(
                    Nonce::from_slice(&nonce),
                    Payload {
                        msg: &plain,
                        aad: &payload_aad(&h.mail_id)?,
                    },
                )
                .map_err(|_| anyhow!("payload encryption failed"))?,
        );
        for r in recipients {
            let (_, x) = r.validate()?;
            let pk = <<X25519HkdfSha256 as hpke::Kem>::PublicKey as Deserializable>::from_bytes(&x)
                .map_err(|_| anyhow!("invalid HPKE public key"))?;
            let (enc, mut ctx) = hpke::setup_sender::<HpkeAead, HkdfSha256, X25519HkdfSha256, _>(
                &OpModeS::Base,
                &pk,
                &wrap_info(&h, &r.pk_fp)?,
                &mut OsRng,
            )
            .map_err(|_| anyhow!("HPKE setup failed"))?;
            let ct = ctx
                .seal(&cek, b"")
                .map_err(|_| anyhow!("HPKE seal failed"))?;
            h.hpke_envelopes.insert(
                r.pk_fp.clone(),
                Envelope {
                    enc: URL_SAFE_NO_PAD.encode(enc.to_bytes()),
                    ct: URL_SAFE_NO_PAD.encode(ct),
                },
            );
        }
    } else {
        payload.push(2);
        payload.extend([0; 12]);
        payload.extend(plain);
    }
    h.payload_size = payload.len() as u64;
    h.payload_hash = hash(&payload);
    let mut pow_prefix = b"FF_POW31\0".to_vec();
    pow_prefix.extend(without(&h, &["pow_nonce", "signature"])?);
    pow_prefix.push(0);
    let mut prefix_hasher = Sha256::new();
    prefix_hasher.update(&pow_prefix);
    for n in 0..=u64::MAX {
        h.pow_nonce = format!("{n:016x}");
        let mut hasher = prefix_hasher.clone();
        hasher.update(h.pow_nonce.as_bytes());
        let digest: [u8; 32] = hasher.finalize().into();
        if has_pow(&digest, difficulty) {
            break;
        }
    }
    h.signature = URL_SAFE_NO_PAD.encode(signing.sign(&signature_input(&h)?).to_bytes());
    verify_header(&h, sender)?;
    Ok((h, payload))
}
/// Verify before opening, passing a matching recipient secret for DIRECT.
pub fn open_mail(
    h: &Header,
    payload: &[u8],
    sender: &PublicIdentity,
    recipient: Option<(&PublicIdentity, &[u8; 32])>,
) -> Result<Body> {
    verify_header(h, sender)?;
    verify_payload(h, payload)?;
    let plain = if h.recipient_type == "DIRECT" {
        let (identity, secret) = recipient.context("recipient required")?;
        let (_, x) = identity.validate()?;
        let xsecret = x25519_dalek::StaticSecret::from(*secret);
        ensure!(
            x25519_dalek::PublicKey::from(&xsecret).to_bytes() == x,
            "recipient secret mismatch"
        );
        let e = h
            .hpke_envelopes
            .get(&identity.pk_fp)
            .context("not a recipient")?;
        let sk =
            <<X25519HkdfSha256 as hpke::Kem>::PrivateKey as Deserializable>::from_bytes(secret)
                .map_err(|_| anyhow!("invalid HPKE secret"))?;
        let enc = <<X25519HkdfSha256 as hpke::Kem>::EncappedKey as Deserializable>::from_bytes(
            &unb64(&e.enc, 32)?,
        )
        .map_err(|_| anyhow!("invalid HPKE encapsulation"))?;
        let mut ctx = hpke::setup_receiver::<HpkeAead, HkdfSha256, X25519HkdfSha256>(
            &OpModeR::Base,
            &sk,
            &enc,
            &wrap_info(h, &identity.pk_fp)?,
        )
        .map_err(|_| anyhow!("HPKE setup failed"))?;
        let cek = ctx
            .open(&unb64(&e.ct, 48)?, b"")
            .map_err(|_| anyhow!("HPKE open failed"))?;
        ChaCha20Poly1305::new_from_slice(&cek)
            .map_err(|_| anyhow!("invalid CEK"))?
            .decrypt(
                Nonce::from_slice(&payload[9..21]),
                Payload {
                    msg: &payload[21..],
                    aad: &payload_aad(&h.mail_id)?,
                },
            )
            .map_err(|_| anyhow!("payload authentication failed"))?
    } else {
        payload[21..].to_vec()
    };
    let b: Body = serde_json::from_slice(&plain)?;
    ensure!(jcs(&b)? == plain, "body is not JCS");
    validate_body(&b, h.recipient_type == "DIRECT")?;
    if h.recipient_type == "PUBLIC" {
        ensure!(
            h.subject_preview == b.subject && h.reply_to_id == b.reply_to_id && h.tags == b.tags,
            "public metadata mismatch"
        );
    }
    Ok(b)
}
fn receipt_input(r: &Receipt) -> Result<Vec<u8>> {
    let mut b = b"FF_RCPT31\0".to_vec();
    b.extend(without(r, &["signature"])?);
    Ok(b)
}
pub fn issue_receipt(
    h: &Header,
    sender: &PublicIdentity,
    receiver: &PublicIdentity,
    signing: &SigningKey,
    confirmed_at: u64,
) -> Result<Receipt> {
    verify_header(h, sender)?;
    let (ed, _) = receiver.validate()?;
    ensure!(
        signing.verifying_key().to_bytes() == ed
            && h.recipient_type == "DIRECT"
            && h.recipient_fps.contains(&receiver.pk_fp)
            && confirmed_at <= MAX_INT,
        "invalid receiver"
    );
    let mut r = Receipt {
        v: 31,
        target_mail_id: h.mail_id.clone(),
        header_hash: header_hash(h)?,
        receiver_fp: receiver.pk_fp.clone(),
        confirmed_at,
        expires_at: h.expires_at,
        signature: String::new(),
    };
    r.signature = URL_SAFE_NO_PAD.encode(signing.sign(&receipt_input(&r)?).to_bytes());
    ensure!(jcs(&r)?.len() <= 1024, "receipt too large");
    Ok(r)
}
pub fn verify_receipt_for_verified_header(
    r: &Receipt,
    h: &Header,
    h_hash: &str,
    receiver: &PublicIdentity,
) -> Result<()> {
    let (ed, _) = receiver.validate()?;
    ensure!(
        jcs(r)?.len() <= 1024
            && r.v == 31
            && r.confirmed_at <= MAX_INT
            && r.target_mail_id == h.mail_id
            && r.header_hash == h_hash
            && r.expires_at == h.expires_at
            && r.receiver_fp == receiver.pk_fp
            && h.recipient_type == "DIRECT"
            && h.recipient_fps.contains(&r.receiver_fp),
        "receipt mismatch"
    );
    let sig = Signature::from_slice(&unb64(&r.signature, 64)?)?;
    VerifyingKey::from_bytes(&ed)?.verify_strict(&receipt_input(r)?, &sig)?;
    Ok(())
}
pub fn verify_receipt(
    r: &Receipt,
    h: &Header,
    sender: &PublicIdentity,
    receiver: &PublicIdentity,
) -> Result<()> {
    verify_header(h, sender)?;
    let h_hash = header_hash(h)?;
    verify_receipt_for_verified_header(r, h, &h_hash, receiver)
}

#[cfg(test)]
pub(crate) fn forge_poison_header_for_test(
    mut h: Header,
    signing: &SigningKey,
    target_fp: &str,
) -> Header {
    h.hpke_envelopes.insert(
        target_fp.to_owned(),
        Envelope {
            enc: URL_SAFE_NO_PAD.encode([0xaa; 32]),
            ct: URL_SAFE_NO_PAD.encode([0xbb; 48]),
        },
    );
    let mut pow_prefix = b"FF_POW31\0".to_vec();
    pow_prefix.extend(without(&h, &["pow_nonce", "signature"]).unwrap());
    pow_prefix.push(0);
    let mut prefix_hasher = Sha256::new();
    prefix_hasher.update(&pow_prefix);
    for n in 0..=u64::MAX {
        h.pow_nonce = format!("{n:016x}");
        let mut hasher = prefix_hasher.clone();
        hasher.update(h.pow_nonce.as_bytes());
        let digest: [u8; 32] = hasher.finalize().into();
        if has_pow(&digest, POW_DIFFICULTY) {
            break;
        }
    }
    h.signature = URL_SAFE_NO_PAD.encode(signing.sign(&signature_input(&h).unwrap()).to_bytes());
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    fn identity(ed_seed: u8, x_seed: u8) -> (PublicIdentity, SigningKey, [u8; 32]) {
        let sign = SigningKey::from_bytes(&[ed_seed; 32]);
        let secret = [x_seed; 32];
        let x = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(secret)).to_bytes();
        let ed = sign.verifying_key().to_bytes();
        (
            PublicIdentity {
                pk_fp: fingerprint(&ed, &x),
                ed25519_pk: URL_SAFE_NO_PAD.encode(ed),
                x25519_pk: URL_SAFE_NO_PAD.encode(x),
                nickname: String::new(),
            },
            sign,
            secret,
        )
    }
    #[test]
    fn jcs_rfc8785_key_order_and_numbers() {
        let v:serde_json::Value=serde_json::from_str(r#"{"numbers":[333333333.33333329,1E30,4.50,2e-3,0.000000000000000000000000001],"string":"€$\u000f\nA'B\"\\\"/"}"#).unwrap();
        assert_eq!(String::from_utf8(jcs(&v).unwrap()).unwrap(),"{\"numbers\":[333333333.3333333,1e+30,4.5,0.002,1e-27],\"string\":\"€$\\u000f\\nA'B\\\"\\\\\\\"/\"}");
    }
    #[test]
    fn rfc9180_a_2_1_base_decrypt() {
        let sk = <<X25519HkdfSha256 as hpke::Kem>::PrivateKey as Deserializable>::from_bytes(
            &hex::decode("8057991eef8f1f1af18f4a9491d16a1ce333f695d4db8e38da75975c4478e0fb")
                .unwrap(),
        )
        .unwrap();
        let enc = <<X25519HkdfSha256 as hpke::Kem>::EncappedKey as Deserializable>::from_bytes(
            &hex::decode("1afa08d3dec047a643885163f1180476fa7ddb54c6a8029ea33f95796bf2ac4a")
                .unwrap(),
        )
        .unwrap();
        let info = hex::decode("4f6465206f6e2061204772656369616e2055726e").unwrap();
        let mut ctx = hpke::setup_receiver::<HpkeAead, HkdfSha256, X25519HkdfSha256>(
            &OpModeR::Base,
            &sk,
            &enc,
            &info,
        )
        .unwrap();
        let ct=hex::decode("1c5250d8034ec2b784ba2cfd69dbdb8af406cfe3ff938e131f0def8c8b60b4db21993c62ce81883d2dd1b51a28").unwrap();
        assert_eq!(
            ctx.open(&ct, b"Count-0").unwrap(),
            b"Beauty is truth, truth beauty"
        );
    }
    #[test]
    fn frozen_two_recipient_vector() {
        let v: serde_json::Value =
            serde_json::from_str(include_str!("../test_vectors/v31_two_recipient.json")).unwrap();
        let sender: PublicIdentity = serde_json::from_value(v["sender"].clone()).unwrap();
        let one: PublicIdentity = serde_json::from_value(v["one"].clone()).unwrap();
        let two: PublicIdentity = serde_json::from_value(v["two"].clone()).unwrap();
        let h: Header = serde_json::from_value(v["header"].clone()).unwrap();
        let r: Receipt = serde_json::from_value(v["receipt"].clone()).unwrap();
        let expected: Body = serde_json::from_value(v["body"].clone()).unwrap();
        let p = URL_SAFE_NO_PAD
            .decode(v["payload"].as_str().unwrap())
            .unwrap();
        let x1: [u8; 32] = hex::decode(v["one_x25519_secret_hex"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap();
        let x2: [u8; 32] = hex::decode(v["two_x25519_secret_hex"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(
            open_mail(&h, &p, &sender, Some((&one, &x1))).unwrap(),
            expected
        );
        assert_eq!(
            open_mail(&h, &p, &sender, Some((&two, &x2))).unwrap(),
            expected
        );
        verify_receipt(&r, &h, &sender, &one).unwrap();
    }
    #[test]
    fn direct_two_recipient_round_trip_and_receipt() {
        let (sender, sign, _) = identity(1, 2);
        let (one, sign1, x1) = identity(3, 4);
        let (two, _, x2) = identity(5, 6);
        let body = Body {
            subject: "hello".into(),
            body_markdown: "world".into(),
            reply_to_id: None,
            tags: vec!["family".into()],
            attachments: vec![],
        };
        let (h, p) = create_mail(
            &sender,
            &sign,
            &[one.clone(), two.clone()],
            &body,
            1000,
            2000,
            "NORMAL",
        )
        .unwrap();
        assert_eq!(open_mail(&h, &p, &sender, Some((&one, &x1))).unwrap(), body);
        assert_eq!(open_mail(&h, &p, &sender, Some((&two, &x2))).unwrap(), body);
        let r = issue_receipt(&h, &sender, &one, &sign1, 1500).unwrap();
        verify_receipt(&r, &h, &sender, &one).unwrap();
        let mut bad = p.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(open_mail(&h, &bad, &sender, Some((&one, &x1))).is_err());
        let mut bad_r = r.clone();
        bad_r.confirmed_at += 1;
        assert!(verify_receipt(&bad_r, &h, &sender, &one).is_err());
        let mut bad_h = h.clone();
        bad_h.subject_preview = "leak".into();
        assert!(verify_header(&bad_h, &sender).is_err());
    }
    #[test]
    fn rejects_lifetime_exceeding_14_days() {
        let (sender, sign, _) = identity(11, 12);
        let (rcpt, _, _) = identity(13, 14);
        let body = Body {
            subject: "ttl".into(),
            body_markdown: "lifetime test".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };
        let (h14, _) = create_mail(
            &sender,
            &sign,
            &[rcpt.clone()],
            &body,
            1_750_000_000,
            1_750_000_000 + MAX_MAIL_LIFETIME_SECS,
            "NORMAL",
        )
        .unwrap();
        verify_header(&h14, &sender).unwrap();
        assert!(create_mail(
            &sender,
            &sign,
            &[rcpt.clone()],
            &body,
            1_750_000_000,
            1_750_000_000 + MAX_MAIL_LIFETIME_SECS + 1,
            "NORMAL",
        )
        .is_err());
        assert!(create_mail(
            &sender,
            &sign,
            &[rcpt.clone()],
            &body,
            1_750_000_000,
            1_750_000_000 + 30 * 86400,
            "NORMAL",
        )
        .is_err());
        let mut forged = h14.clone();
        forged.expires_at = forged.created_at + MAX_MAIL_LIFETIME_SECS + 1;
        forged.signature = URL_SAFE_NO_PAD.encode(sign.sign(&signature_input(&forged).unwrap()).to_bytes());
        assert!(verify_header(&forged, &sender).is_err());
    }
}
