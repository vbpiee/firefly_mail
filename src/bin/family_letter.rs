//! End-to-end offline simulation. CORE2 must be an explicitly provided empty directory.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ed25519_dalek::SigningKey;
use firefly_mail::{
    media::{self, Snapshot, UsbConfig},
    node::{Node, Session},
    protocol::{self, Attachment, Body, PublicIdentity},
};
use std::{fs, path::Path};
use tempfile::TempDir;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
fn identity(seed: u8) -> (PublicIdentity, [u8; 32], [u8; 32]) {
    let s = [seed; 32];
    let x = [seed + 10; 32];
    let ed = SigningKey::from_bytes(&s).verifying_key().to_bytes();
    let xp = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(x)).to_bytes();
    (
        PublicIdentity {
            pk_fp: protocol::fingerprint(&ed, &xp),
            ed25519_pk: URL_SAFE_NO_PAD.encode(ed),
            x25519_pk: URL_SAFE_NO_PAD.encode(xp),
            nickname: format!("family-{seed}"),
        },
        s,
        x,
    )
}
fn node(
    path: &Path,
    name: &str,
    id: &PublicIdentity,
    s: &[u8; 32],
    x: &[u8; 32],
) -> Result<(Node, Session)> {
    let n = Node::open(path)?;
    let account = n.create_account(name, name, "test-password")?;
    n.add_identity(&account, id, s, x)?;
    Ok((n, account))
}
fn init(path: &Path, seed: u8, kind: &str, bound: Vec<String>) -> Result<()> {
    fs::create_dir_all(path)?;
    if fs::read_dir(path)?.next().is_some() {
        return Err(format!("directory must be empty: {}", path.display()).into());
    }
    let config = UsbConfig::signed(&SigningKey::from_bytes(&[seed; 32]), kind, 1, bound)?;
    media::publish(
        path,
        None,
        Some(&serde_jcs::to_vec(&config)?),
        &Snapshot::default(),
        true,
        || true,
    )?;
    Ok(())
}
fn exchange(n: &Node, path: &Path, core: bool, now: u64) -> Result<()> {
    let prev = media::recover(path)?;
    n.scan_import(path, &prev, core, now)?;
    let delta = n.export_set(
        &prev.config.bound_mail_fps,
        prev.config.usb_type == "CORE_NODE",
        now,
    )?;
    let mut merged = media::merge(&prev.snapshot, &delta)?;
    let identities: std::collections::BTreeMap<String, PublicIdentity> = merged
        .users
        .iter()
        .map(|v| serde_json::from_value::<PublicIdentity>(v.clone()))
        .collect::<std::result::Result<Vec<_>, _>>()?
        .into_iter()
        .map(|i| (i.pk_fp.clone(), i))
        .collect();
    let receipts: Vec<protocol::Receipt> = merged
        .receipts
        .iter()
        .map(|v| serde_json::from_value(v.clone()))
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for row in &mut merged.index {
        let h: protocol::Header = serde_json::from_value(row["header"].clone())?;
        if h.recipient_type != "DIRECT" {
            continue;
        }
        let Some(sender) = identities.get(&h.sender_fp) else {
            continue;
        };
        let all = h.recipient_fps.iter().all(|fp| {
            identities.get(fp).is_some_and(|receiver| {
                receipts.iter().any(|r| {
                    r.target_mail_id == h.mail_id
                        && r.receiver_fp == *fp
                        && protocol::verify_receipt(r, &h, sender, receiver).is_ok()
                })
            })
        });
        if all {
            row["role"] = serde_json::json!("EVIDENCE");
            merged.payloads.remove(&h.mail_id);
        }
    }
    media::publish(path, Some(&prev), None, &merged, true, || false)?;
    Ok(())
}
fn run() -> Result<()> {
    let args: Vec<_> = std::env::args().collect();
    if args.len() != 2 {
        return Err("usage: family_letter EXPLICIT_EMPTY_CORE2_DIRECTORY".into());
    }
    let core2 = Path::new(&args[1]);
    let tmp = TempDir::new()?.keep();
    let z = tmp.join("zhang");
    let z2 = tmp.join("zhang-partial");
    let momdisk = tmp.join("mom");
    let brodisk = tmp.join("bro");
    let core1 = tmp.join("core1");
    let (a, asig, ax) = identity(1);
    let (m, ms, mx) = identity(2);
    let (b, bs, bx) = identity(3);
    let (an, account) = node(&tmp.join("sender.sqlite"), "zhang", &a, &asig, &ax)?;
    let (mn, ma) = node(&tmp.join("mother.sqlite"), "mom", &m, &ms, &mx)?;
    let (bn, ba) = node(&tmp.join("brother.sqlite"), "bro", &b, &bs, &bx)?;
    let (partial, partial_session) = node(&tmp.join("partial.sqlite"), "zhang", &a, &asig, &ax)?;
    let cn = Node::open(tmp.join("community.sqlite"))?;
    drop(ba);
    for id in [&m, &b] {
        an.import_identity(id)?;
        partial.import_identity(id)?;
    }
    init(&z, 11, "FIREFLY_NODE", vec![a.pk_fp.clone()])?;
    init(&z2, 16, "FIREFLY_NODE", vec![a.pk_fp.clone()])?;
    init(&momdisk, 12, "FIREFLY_NODE", vec![m.pk_fp.clone()])?;
    init(&brodisk, 13, "FIREFLY_NODE", vec![b.pk_fp.clone()])?;
    init(&core1, 14, "CORE_NODE", vec![])?;
    init(core2, 15, "CORE_NODE", vec![])?;
    let now = 1_700_000_000;
    let wav: Vec<u8> = vec![
        82, 73, 70, 70, 38, 0, 0, 0, 87, 65, 86, 69, 102, 109, 116, 32, 16, 0, 0, 0, 1, 0, 1, 0,
        64, 31, 0, 0, 128, 62, 0, 0, 2, 0, 16, 0, 100, 97, 116, 97, 2, 0, 0, 0, 0, 0,
    ];
    let body = Body {
        subject: "家书".into(),
        body_markdown: "平安顺遂".into(),
        reply_to_id: None,
        tags: vec![],
        attachments: vec![Attachment {
            filename: "hello.wav".into(),
            mime_type: "audio/wav".into(),
            size_bytes: wav.len() as u64,
            data_b64: URL_SAFE_NO_PAD.encode(&wav),
        }],
    };
    let (h, p) = protocol::create_mail(
        &a,
        &SigningKey::from_bytes(&asig),
        &[m.clone(), b.clone()],
        &body,
        now,
        now + 604800,
        "NORMAL",
    )?;
    an.compose(&account, &h, &p, &body, now)?;
    partial.compose(&partial_session, &h, &p, &body, now)?;
    exchange(&an, &z, false, now)?;
    exchange(&cn, &z, true, now)?;
    exchange(&cn, &core1, true, now)?;
    exchange(&cn, core2, true, now)?;
    exchange(&cn, &momdisk, true, now)?;
    exchange(&mn, &momdisk, false, now)?;
    assert_eq!(mn.receipt_count(&h.mail_id)?, 0);
    mn.process_unlocked(&ma, now + 1)?;
    exchange(&mn, &momdisk, false, now)?;
    exchange(&cn, &momdisk, true, now)?;
    assert_eq!(cn.receipt_count(&h.mail_id)?, 1);
    exchange(&cn, &z2, true, now)?;
    exchange(&partial, &z2, false, now)?;
    assert_eq!(
        partial.historical_count(&partial_session, &h.mail_id, &a.pk_fp)?,
        1
    );
    exchange(&cn, &brodisk, true, now)?;
    exchange(&bn, &brodisk, false, now)?;
    assert_eq!(bn.receipt_count(&h.mail_id)?, 1);
    let ba = bn.unlock("bro", "test-password")?;
    bn.process_unlocked(&ba, now + 2)?;
    exchange(&bn, &brodisk, false, now)?;
    exchange(&cn, &brodisk, true, now)?;
    assert_eq!(cn.receipt_count(&h.mail_id)?, 2);
    exchange(&cn, core2, true, now)?;
    let core2_active = media::recover(core2)?;
    assert!(!core2_active.snapshot.payloads.contains_key(&h.mail_id));
    assert!(core2_active
        .snapshot
        .index
        .iter()
        .any(|v| v["header"]["mail_id"] == h.mail_id && v["role"] == "EVIDENCE"));
    exchange(&cn, &z, true, now)?;
    exchange(&an, &z, false, now)?;
    assert_eq!(an.receipt_count(&h.mail_id)?, 2);
    let mb: Body = serde_json::from_slice(&mn.read_archive(&ma, &h.mail_id, &m.pk_fp, "INBOX")?)?;
    let bb: Body = serde_json::from_slice(&bn.read_archive(&ba, &h.mail_id, &b.pk_fp, "INBOX")?)?;
    assert_eq!(mb, body);
    assert_eq!(bb, body);
    partial.gc(now + 604800 + 43201, true)?;
    drop(partial_session);
    drop(partial);
    let reopened = Node::open(tmp.join("partial.sqlite"))?;
    let unlocked = reopened.unlock("zhang", "test-password")?;
    assert_eq!(
        reopened.historical_count(&unlocked, &h.mail_id, &a.pk_fp)?,
        1
    );
    assert!(reopened
        .read_archive(&unlocked, &h.mail_id, &a.pk_fp, "SENT")
        .is_ok());
    println!(
        "{}",
        serde_json::json!({"status":"ok","mail_id":h.mail_id,"normal_receipts":2,"partial_receipts":1,"normal_confirmed":"2/2","independent_after_expiry":"1/2","nodes_directory":tmp.display().to_string(),"core2_directory":core2.display().to_string()})
    );
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1)
    }
}
