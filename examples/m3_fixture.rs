//! Build an isolated account database and two signed media snapshots for desktop acceptance.
use anyhow::{ensure, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ed25519_dalek::SigningKey;
use firefly_mail::{
    media::{self, Snapshot, UsbConfig},
    node::Node,
    protocol::{self, Body, Header, PublicIdentity},
};
use serde_json::json;
use std::{
    collections::BTreeMap,
    fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

fn identity(seed: u8) -> (PublicIdentity, SigningKey, [u8; 32]) {
    let signing = SigningKey::from_bytes(&[seed; 32]);
    let x = [seed + 40; 32];
    let ed = signing.verifying_key().to_bytes();
    let xp = x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from(x)).to_bytes();
    (
        PublicIdentity {
            pk_fp: protocol::fingerprint(&ed, &xp),
            nickname: format!("fixture-{seed}"),
            ed25519_pk: URL_SAFE_NO_PAD.encode(ed),
            x25519_pk: URL_SAFE_NO_PAD.encode(xp),
        },
        signing,
        x,
    )
}
struct Letter {
    header: Header,
    payload: Vec<u8>,
    title: String,
    sender: PublicIdentity,
}
fn letter(seed: u8, n: u8, recipients: &[PublicIdentity], now: u64) -> Result<Letter> {
    let (sender, key, _) = identity(seed);
    let title = format!("验收邮件 {seed}-{n}");
    let body = Body {
        subject: title.clone(),
        body_markdown: format!("投递核对 {seed}-{n}"),
        tags: vec![],
        attachments: vec![],
        reply_to_id: None,
    };
    let (header, payload) = protocol::create_mail(
        &sender,
        &key,
        recipients,
        &body,
        now,
        now + 604800,
        "NORMAL",
    )?;
    Ok(Letter {
        header,
        payload,
        title,
        sender,
    })
}
fn volume(root: &Path, seed: u8, mail: &[&Letter], receiver: &PublicIdentity) -> Result<()> {
    fs::create_dir(root)?;
    let cfg = UsbConfig::signed(
        &SigningKey::from_bytes(&[seed; 32]),
        "FIREFLY_NODE",
        1,
        vec![receiver.pk_fp.clone()],
    )?;
    let mut snap = Snapshot::default();
    let mut users = BTreeMap::new();
    for msg in mail {
        users.insert(&msg.sender.pk_fp, &msg.sender);
        snap.index.push(json!({"header":msg.header,"role":"CARRY"}));
        snap.payloads
            .insert(msg.header.mail_id.clone(), msg.payload.clone());
    }
    users.insert(&receiver.pk_fp, receiver);
    snap.users = users
        .values()
        .map(serde_json::to_value)
        .collect::<Result<_, _>>()?;
    media::publish(
        root,
        None,
        Some(&serde_jcs::to_vec(&cfg)?),
        &snap,
        true,
        || true,
    )?;
    Ok(())
}
fn main() -> Result<()> {
    let path = std::env::args_os().nth(1).expect("empty fixture directory");
    let root = Path::new(&path);
    ensure!(
        fs::read_dir(root)?.next().is_none(),
        "fixture directory must be empty"
    );
    let (recipient, sk, x) = identity(8);
    let node = Node::open(root.join("firefly.sqlite"))?;
    let admin = node.create_account("admin", "admin", "fixture-only")?;
    node.add_identity(&admin, &recipient, &sk.to_bytes(), &x)?;
    node.create_account("reader", "reader", "fixture-only")?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
    let mut direct = vec![];
    for seed in 1..=3 {
        for n in 1..=2 {
            direct.push(letter(seed, n, std::slice::from_ref(&recipient), now)?);
        }
    }
    direct.sort_by(|a, b| a.header.mail_id.cmp(&b.header.mail_id));
    let last = direct.last().unwrap();
    let quota = direct.iter().find(|m| m.sender != last.sender).unwrap();
    let banned = direct
        .iter()
        .find(|m| m.sender != last.sender && m.sender != quota.sender)
        .unwrap();
    let batch: Vec<_> = direct
        .iter()
        .filter(|m| m.sender == quota.sender || m.title == last.title || m.title == banned.title)
        .collect();
    volume(&root.join("mixed"), 40, &batch, &recipient)?;
    let backbone = root.join("backbone");
    fs::create_dir(&backbone)?;
    let cfg = UsbConfig::signed(&SigningKey::from_bytes(&[42; 32]), "CORE_NODE", 1, vec![])?;
    media::publish(
        &backbone,
        None,
        Some(&serde_jcs::to_vec(&cfg)?),
        &Snapshot::default(),
        true,
        || true,
    )?;
    let public = [
        letter(4, 1, &[], now)?,
        letter(4, 2, &[], now)?,
        letter(5, 1, &[], now)?,
    ];
    volume(
        &root.join("public"),
        41,
        &public.iter().collect::<Vec<_>>(),
        &recipient,
    )?;
    let order: Vec<_> = batch
        .iter()
        .map(|m| json!({"id":m.header.mail_id,"subject":m.title,"sender":m.sender.pk_fp}))
        .collect();
    fs::write(
        root.join("fixture.json"),
        serde_json::to_vec_pretty(
            &json!({"banned":banned.sender.pk_fp,"last":last.title,"order":order}),
        )?,
    )?;
    Ok(())
}
