//! Explicit-path image test harness; never discovers, mounts or ejects devices.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ed25519_dalek::SigningKey;
use firefly_mail::{
    media::{self, Snapshot, UsbConfig},
    protocol::{self, Body, Header, PublicIdentity},
};
use std::path::Path;
fn identity(seed: u8) -> (PublicIdentity, SigningKey) {
    let key = SigningKey::from_bytes(&[seed; 32]);
    let ed = key.verifying_key().to_bytes();
    let x =
        x25519_dalek::PublicKey::from(&x25519_dalek::StaticSecret::from([seed + 1; 32])).to_bytes();
    (
        PublicIdentity {
            pk_fp: protocol::fingerprint(&ed, &x),
            ed25519_pk: URL_SAFE_NO_PAD.encode(ed),
            x25519_pk: URL_SAFE_NO_PAD.encode(x),
            nickname: String::new(),
        },
        key,
    )
}
fn report(r: &media::Recovered) {
    println!(
        "generation={} commit={} read_only={} letters={} receipts={}",
        r.commit.generation,
        r.commit.commit_id,
        r.read_only,
        r.snapshot.index.len(),
        r.snapshot.receipts.len()
    );
}
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 3 {
        return Err("usage: media_image init|append|recover EXPLICIT_MOUNT_PATH".into());
    }
    let root = Path::new(&args[2]);
    match args[1].as_str() {
        "init" => {
            let key = SigningKey::from_bytes(&[42; 32]);
            let cfg = UsbConfig::signed(&key, "FIREFLY_NODE", 1, vec![])?;
            let b = serde_jcs::to_vec(&cfg)?;
            let (sender, sign) = identity(3);
            let (mom, _) = identity(5);
            let (bro, _) = identity(7);
            let body = Body {
                subject: "Family letter".into(),
                body_markdown: "Hello family".into(),
                reply_to_id: None,
                tags: vec![],
                attachments: vec![],
            };
            let (header, payload) = protocol::create_mail(
                &sender,
                &sign,
                &[mom.clone(), bro.clone()],
                &body,
                1_796_966_400,
                1_797_571_200,
                "NORMAL",
            )?;
            let mut data = Snapshot::default();
            data.users = vec![
                serde_json::to_value(sender)?,
                serde_json::to_value(mom)?,
                serde_json::to_value(bro)?,
            ];
            data.index
                .push(serde_json::json!({"role":"CARRY","header":header}));
            data.payloads.insert(header.mail_id, payload);
            media::publish(root, None, Some(&b), &data, true, || true)?;
            report(&media::recover(root)?);
        }
        "append" => {
            let r = media::recover(root)?;
            let mut data = r.snapshot.clone();
            let header: Header = serde_json::from_value(data.index[0]["header"].clone())?;
            let (sender, _) = identity(3);
            let (mom, key) = identity(5);
            let receipt = protocol::issue_receipt(&header, &sender, &mom, &key, 1_796_966_401)?;
            let v = serde_json::to_value(receipt)?;
            if !data.receipts.contains(&v) {
                data.receipts.push(v);
            }
            media::publish(root, Some(&r), None, &data, true, || false)?;
            report(&media::recover(root)?);
        }
        "recover" => report(&media::recover(root)?),
        _ => return Err("unknown command".into()),
    }
    Ok(())
}
fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}
