//! 流量模型：按泊松过程为每个身份生成发信计划，并在多线程中预计算 PoW / HPKE 加密邮件。

use crate::profile::*;
use crate::world::World;
use anyhow::Result;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use ed25519_dalek::SigningKey;
use firefly_mail::protocol::{self, Attachment, Body, Header, PublicIdentity};
use rand::{rngs::StdRng, seq::SliceRandom, Rng, RngCore, SeedableRng};
use sha2::{Digest, Sha256};

#[derive(Clone, Debug)]
pub struct Plan {
    pub sender: usize,
    pub recipients: Vec<usize>,
    pub public: bool,
    pub at: u64,
    pub ttl_days: u64,
    pub raw_bytes: u64,
    pub class: &'static str,
    pub urgent: bool,
    pub cross: bool,
    pub sybil: bool,
    pub burst: bool,
}

pub struct Prepared {
    pub header: Header,
    pub payload: Vec<u8>,
    pub body: Body,
    pub body_hash: [u8; 32],
}

fn exp_sample(rng: &mut StdRng, rate_per_sec: f64) -> u64 {
    let u: f64 = rng.gen_range(f64::MIN_POSITIVE..1.0);
    (-u.ln() / rate_per_sec) as u64
}

fn pick_weighted<T: Copy>(rng: &mut StdRng, items: &[(T, f64)]) -> T {
    let total: f64 = items.iter().map(|x| x.1).sum();
    let mut r = rng.gen_range(0.0..total);
    for (v, w) in items {
        if r < *w {
            return *v;
        }
        r -= w;
    }
    items.last().unwrap().0
}

pub fn generate_plans(w: &World) -> Vec<Plan> {
    let p = &w.p;
    let mut rng = StdRng::seed_from_u64(w.seed ^ 0x7472_6166_6669_63);
    let mut plans = Vec::new();
    for (i, id) in w.ids.iter().enumerate() {
        if id.sybil {
            continue;
        }
        let mut t = T0 + 6 * HOUR;
        let end = T0 + p.send_days * DAY;
        while t < end {
            let day = (t - T0) / DAY;
            let mult = match p.burst {
                Some((d, m)) if d == day => m,
                _ => 1.0,
            };
            // 白天 (7–23 点) 发信，夜间顺延
            let rate = p.rate_per_identity_day * mult / (16.0 * HOUR as f64);
            t += exp_sample(&mut rng, rate).max(60);
            let hour = ((t - T0) % DAY) / HOUR;
            if !(7..23).contains(&hour) {
                let next_day = (t - T0) / DAY + if hour >= 23 { 1 } else { 0 };
                t = T0 + next_day * DAY + 7 * HOUR + rng.gen_range(0..1800);
                continue;
            }
            if t >= end {
                break;
            }
            let burst = matches!(p.burst, Some((d, _)) if d == (t - T0) / DAY);
            let public = rng.gen_bool(p.public_ratio);
            let mut recipients = vec![];
            let mut cross = false;
            if !public {
                let n = if rng.gen_bool(p.multi_ratio) { rng.gen_range(2..=4) } else { 1 };
                for _ in 0..n {
                    let use_cross = !id.cross.is_empty() && (id.intra.is_empty() || rng.gen_bool(p.cross_ratio));
                    let pool = if use_cross { &id.cross } else { &id.intra };
                    if let Some(&r) = pool.choose(&mut rng) {
                        if !recipients.contains(&r) {
                            recipients.push(r);
                            cross |= w.ids[r].region != id.region;
                        }
                    }
                }
                if recipients.is_empty() {
                    continue;
                }
            }
            let mut class_items: Vec<((u64, u64, &'static str), f64)> =
                p.sizes.classes.iter().map(|(pr, lo, hi, name)| ((*lo, *hi, *name), *pr)).collect();
            if public {
                class_items.retain(|((_, hi, name), _)| *name != "video" && *hi <= 1_400 * KIB);
            }
            let (lo, hi, class) = pick_weighted(&mut rng, &class_items);
            let raw_bytes = rng.gen_range(lo..=hi.max(lo));
            let ttl_days = pick_weighted(&mut rng, &p.ttl_mix.iter().map(|(d, w)| (*d, *w)).collect::<Vec<_>>());
            plans.push(Plan {
                sender: i,
                recipients,
                public,
                at: t,
                ttl_days,
                raw_bytes,
                class,
                urgent: rng.gen_bool(p.urgent_ratio),
                cross,
                sybil: false,
                burst,
            });
        }
    }
    // 女巫泛洪计划
    let legit: Vec<usize> = (0..w.ids.len()).filter(|&i| !w.ids[i].sybil).collect();
    for f in &p.faults {
        if let Fault::Sybil { household, day, mails_each, .. } = f {
            let start = T0 + (day * DAY as f64) as u64;
            let node = w.households[*household].node;
            for (i, id) in w.ids.iter().enumerate() {
                if !(id.sybil && id.node == node) {
                    continue;
                }
                for k in 0..*mails_each {
                    let r = *legit.choose(&mut rng).unwrap();
                    plans.push(Plan {
                        sender: i,
                        recipients: vec![r],
                        public: false,
                        at: start + (k as u64) * 30 + rng.gen_range(0..1800),
                        ttl_days: 7,
                        raw_bytes: rng.gen_range(512..4096),
                        class: "text",
                        urgent: rng.gen_bool(0.5),
                        cross: w.ids[r].region != id.region,
                        sybil: true,
                        burst: false,
                    });
                }
            }
        }
    }
    plans.sort_by_key(|p| p.at);
    plans
}

struct Job<'a> {
    idx: usize,
    plan: &'a Plan,
    sender: PublicIdentity,
    sk: [u8; 32],
    recipients: Vec<PublicIdentity>,
    created_at: u64,
    pow_bits: u8,
    seed: u64,
}

fn prepare_one(job: &Job) -> Result<Prepared> {
    let mut rng = StdRng::seed_from_u64(job.seed ^ (job.idx as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
    let len = (job.plan.raw_bytes as usize).max(32);
    let (mime, ext, raw) = match job.plan.class {
        "image" => {
            let mut buf = vec![0u8; len];
            rng.fill_bytes(&mut buf);
            let hdr = [0xff, 0xd8, 0xff, 0xe0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01];
            buf[..hdr.len()].copy_from_slice(&hdr);
            ("image/jpeg", "jpg", buf)
        }
        "audio" => {
            let mut buf = vec![0u8; len];
            rng.fill_bytes(&mut buf);
            buf[..4].copy_from_slice(b"OggS");
            ("audio/ogg", "ogg", buf)
        }
        "video" => {
            let mut buf = vec![0u8; len];
            rng.fill_bytes(&mut buf);
            let hdr = [0x00, 0x00, 0x00, 0x18, b'f', b't', b'y', b'p', b'i', b's', b'o', b'm'];
            buf[..hdr.len()].copy_from_slice(&hdr);
            ("video/mp4", "mp4", buf)
        }
        _ => {
            // 合法 UTF-8 纯文本（无 NUL），满足 protocol::validate_body 的 .txt 规则
            const ALPH: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789 .,;:!?-_/\n";
            let mut buf = Vec::with_capacity(len);
            let mut raw_rnd = vec![0u8; len];
            rng.fill_bytes(&mut raw_rnd);
            for b in raw_rnd {
                buf.push(ALPH[(b as usize) % ALPH.len()]);
            }
            ("text/plain", "txt", buf)
        }
    };
    let body = Body {
        subject: format!("[OPS#{:06}] {}", job.idx, if job.plan.public { "公共告示" } else { "家书" }),
        body_markdown: format!("运营回归测试邮件 #{} · 类别 {} · {} 字节附件", job.idx, job.plan.class, raw.len()),
        reply_to_id: None,
        tags: vec![],
        attachments: vec![Attachment {
            filename: format!("ops_{:06}.{ext}", job.idx),
            mime_type: mime.into(),
            size_bytes: raw.len() as u64,
            data_b64: URL_SAFE_NO_PAD.encode(&raw),
        }],
    };
    let sk = SigningKey::from_bytes(&job.sk);
    let (header, payload) = protocol::create_mail_with_pow(
        &job.sender,
        &sk,
        &job.recipients,
        &body,
        job.created_at,
        job.created_at + job.plan.ttl_days * DAY,
        if job.plan.urgent { "URGENT" } else { "NORMAL" },
        job.pow_bits,
    )?;
    let body_hash: [u8; 32] = Sha256::digest(serde_json::to_vec(&body)?).into();
    Ok(Prepared { header, payload, body, body_hash })
}

/// 并行预计算一批发信计划（PoW 是 CPU 主要开销）。`created_at` 采用发件节点当时的本机时钟。
pub fn prepare_batch(w: &World, plans: &[Plan], indices: &[usize], threads: usize) -> Vec<(usize, Result<Prepared>)> {
    let jobs: Vec<Job> = indices
        .iter()
        .map(|&idx| {
            let plan = &plans[idx];
            let s = &w.ids[plan.sender];
            let pow_bits = w.nodes[s.node].node.as_ref().and_then(|n| n.outbound_pow_bits().ok()).unwrap_or(protocol::POW_DIFFICULTY);
            Job {
                idx,
                plan,
                sender: s.card.clone(),
                sk: s.sk,
                recipients: plan.recipients.iter().map(|&r| w.ids[r].card.clone()).collect(),
                created_at: w.nodes[s.node].local_now(plan.at),
                pow_bits,
                seed: w.seed,
            }
        })
        .collect();
    let threads = threads.max(1);
    let chunk = jobs.len().div_ceil(threads).max(1);
    let mut out: Vec<(usize, Result<Prepared>)> = Vec::with_capacity(jobs.len());
    std::thread::scope(|scope| {
        let handles: Vec<_> = jobs
            .chunks(chunk)
            .map(|c| scope.spawn(move || c.iter().map(|j| (j.idx, prepare_one(j))).collect::<Vec<_>>()))
            .collect();
        for h in handles {
            out.extend(h.join().expect("PoW 线程崩溃"));
        }
    });
    out
}
