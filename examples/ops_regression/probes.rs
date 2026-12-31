//! 定向探针与跨进程故障注入：
//! - 断电：在子进程中执行完整桌面同步，于「新代已写完、COMMIT 未切换」或随机时刻 SIGKILL；
//! - 并发互斥：一个进程同步中途被暂停时，另一节点同时插入同一块盘；
//! - 防回退：插入旧代字节克隆盘；
//! - 内存峰值：子进程同步满载骨干 U 盘并读取 ru_maxrss；
//! - 介质位翻转。

use crate::ledger::Ledger;
use crate::profile::*;
use crate::world::{self, desktop_sync, inspect_drive, World, PASSWORD};
use anyhow::{anyhow, Context, Result};
use firefly_mail::{media, node::Node};
use rand::Rng;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const PAUSE_ENV: &str = "FIREFLY_MEDIA_PAUSE_BEFORE_COMMIT";

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum Status {
    Pass,
    Fail,
    Warn,
    /// 失败且与既有审计报告中的已知缺陷吻合
    Known,
    Info,
}

impl Status {
    pub fn icon(self) -> &'static str {
        match self {
            Status::Pass => "✅ PASS",
            Status::Fail => "❌ FAIL",
            Status::Warn => "⚠️ WARN",
            Status::Known => "🟠 已知缺陷",
            Status::Info => "ℹ️ INFO",
        }
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Check {
    pub id: String,
    pub category: String,
    pub title: String,
    pub status: Status,
    pub detail: String,
}

pub fn check(id: &str, category: &str, title: &str, status: Status, detail: String) -> Check {
    Check { id: id.into(), category: category.into(), title: title.into(), status, detail }
}

/// 子进程入口：`__child sync <db> <username> <usb_root> <now>` / `__child unlock <db> <username>`
pub fn child_main(args: &[String]) -> Result<()> {
    let cmd = args.first().map(String::as_str).unwrap_or("");
    let node = Node::open(args.get(1).ok_or_else(|| anyhow!("缺少 db"))?)?;
    let session = node.unlock(args.get(2).ok_or_else(|| anyhow!("缺少用户名"))?, PASSWORD)?;
    match cmd {
        "sync" => {
            let root = PathBuf::from(&args[3]);
            let now: u64 = args[4].parse()?;
            let o = desktop_sync(&node, &session, &root, now)?;
            println!("OK gen={} sent={} received={} deferred={}", o.summary.generation, o.summary.sent, o.summary.received, o.summary.deferred);
        }
        "unlock" => println!("OK unlocked"),
        other => anyhow::bail!("未知子命令 {other}"),
    }
    Ok(())
}

fn spawn_child(args: &[&str], pause: bool) -> Result<Child> {
    let exe = std::env::current_exe()?;
    let mut cmd = Command::new(exe);
    cmd.arg("__child").args(args).stdout(Stdio::null()).stderr(Stdio::piped());
    if pause {
        cmd.env(PAUSE_ENV, "1");
    } else {
        cmd.env_remove(PAUSE_ENV);
    }
    Ok(cmd.spawn()?)
}

/// 等待子进程退出并返回 (是否成功, 峰值 RSS 字节)。
#[cfg(unix)]
fn wait_rss(child: Child) -> Result<(bool, u64, String)> {
    let mut child = child;
    let mut stderr = String::new();
    if let Some(mut e) = child.stderr.take() {
        use std::io::Read;
        let _ = e.read_to_string(&mut stderr);
    }
    let pid = child.id() as libc::pid_t;
    let mut status: libc::c_int = 0;
    let mut ru: libc::rusage = unsafe { std::mem::zeroed() };
    let r = unsafe { libc::wait4(pid, &mut status, 0, &mut ru) };
    if r < 0 {
        return Err(anyhow!("wait4 失败"));
    }
    let ok = libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0;
    let rss = if cfg!(target_os = "macos") { ru.ru_maxrss as u64 } else { ru.ru_maxrss as u64 * 1024 };
    std::mem::forget(child);
    Ok((ok, rss, stderr))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
pub enum CrashMode {
    /// 新一代目录已完整写入并校验、COMMIT.json 尚未切换时断电（最危险窗口）
    BeforeCommit,
    /// 同步过程中任意时刻断电
    Random,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct CrashRecord {
    pub at: u64,
    pub drive: String,
    pub node: String,
    pub mode: CrashMode,
    pub killed: bool,
    pub gen_before: u64,
    pub gen_after_crash: u64,
    pub read_only_after_crash: bool,
    pub recovered: bool,
    pub recovery_error: String,
    pub orphans_after: usize,
    pub orphan_bytes_after: u64,
}

/// 以子进程执行同步并在指定时机 SIGKILL，模拟拔盘 / 断电。随后由调用方执行正常同步作为恢复。
pub fn crash_sync(w: &mut World, d: usize, n: usize, now: u64, mode: CrashMode) -> Result<CrashRecord> {
    let root = w.drives[d].root.clone();
    let gen_before = inspect_drive(&root).map(|i| i.generation).unwrap_or(0);
    let local = w.nodes[n].local_now(now);
    let op = w.nodes[n].operator;
    let db = w.nodes[n].db_path.to_string_lossy().to_string();
    let user = w.accounts[op].username.clone();
    let root_s = root.to_string_lossy().to_string();
    let now_s = local.to_string();
    let mut child = spawn_child(&["sync", &db, &user, &root_s, &now_s], mode == CrashMode::BeforeCommit)?;
    let mut killed = false;
    match mode {
        CrashMode::BeforeCommit => {
            let marker = root.join(".firefly-ready");
            let start = Instant::now();
            loop {
                if marker.exists() {
                    child.kill()?;
                    killed = true;
                    break;
                }
                if child.try_wait()?.is_some() || start.elapsed() > Duration::from_secs(600) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        CrashMode::Random => {
            // 子进程需先完成 Argon2id(64 MiB) 解锁（约数百毫秒），再加上一次同步的估计耗时
            let est = 400.0 + w.drives[d].last_sync_ms.max(50.0);
            let delay = w.rng.gen_range(0.05..1.0) * est;
            std::thread::sleep(Duration::from_millis(delay as u64));
            if child.try_wait()?.is_none() {
                child.kill()?;
                killed = true;
            }
        }
    }
    let _ = child.wait();
    let meta = media::recover_meta(&root);
    let (gen_after_crash, read_only_after_crash) = match &meta {
        Ok(m) => (m.commit.generation, m.read_only),
        Err(_) => (0, true),
    };
    Ok(CrashRecord {
        at: now,
        drive: w.drives[d].label.clone(),
        node: w.nodes[n].name.clone(),
        mode,
        killed,
        gen_before,
        gen_after_crash,
        read_only_after_crash,
        recovered: false,
        recovery_error: String::new(),
        orphans_after: 0,
        orphan_bytes_after: 0,
    })
}

fn pick_firefly_drive(w: &World, now: u64) -> Option<usize> {
    (0..w.drives.len()).find(|&d| {
        let x = &w.drives[d];
        !x.core && x.active && !x.bricked && w.nodes[x.a].up(now) && w.nodes[x.b].up(now)
    })
}

/// 并发互斥探针：节点 A 的同步进程在提交前被挂起（持有 .firefly.lock），
/// 同一块盘被另一节点同时同步，必须被拒绝；随后 A 完成提交且介质一致。
pub fn lock_probe(w: &mut World, ledger: &mut Ledger, now: u64) -> Result<Check> {
    let Some(d) = pick_firefly_drive(w, now) else {
        return Ok(check("P-LOCK", "并发与介质一致性", "同一 U 盘跨进程并发写互斥", Status::Info, "无可用萤火 U 盘，跳过".into()));
    };
    let (home, core) = (w.drives[d].a, w.drives[d].b);
    let root = w.drives[d].root.clone();
    let gen_before = inspect_drive(&root)?.generation;
    let db = w.nodes[home].db_path.to_string_lossy().to_string();
    let user = w.accounts[w.nodes[home].operator].username.clone();
    let mut child = spawn_child(&["sync", &db, &user, &root.to_string_lossy(), &w.nodes[home].local_now(now).to_string()], true)?;
    let marker = root.join(".firefly-ready");
    let start = Instant::now();
    while !marker.exists() {
        if child.try_wait()?.is_some() || start.elapsed() > Duration::from_secs(300) {
            return Ok(check("P-LOCK", "并发与介质一致性", "同一 U 盘跨进程并发写互斥", Status::Fail, "子进程未到达提交前暂停点".into()));
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let op_c = w.nodes[core].operator;
    let concurrent = {
        let node = w.nodes[core].node()?;
        desktop_sync(node, w.accounts[op_c].session.as_ref().unwrap(), &root, w.nodes[core].local_now(now))
    };
    fs::remove_file(&marker)?;
    let status = child.wait()?;
    let meta = media::recover_meta(&root)?;
    ledger.observe(w, home, Some(w.nodes[home].operator), now)?;
    ledger.observe(w, core, Some(op_c), now)?;
    let blocked = concurrent.is_err();
    let ok = blocked && status.success() && !meta.read_only && meta.commit.generation == gen_before + 1;
    Ok(check(
        "P-LOCK",
        "并发与介质一致性",
        "同一 U 盘跨进程并发写互斥",
        if ok { Status::Pass } else { Status::Fail },
        format!(
            "{}：{} 进程挂起于提交前，{} 并发同步结果 = {}；挂起进程恢复后退出码 {:?}，介质 gen {}→{} read_only={}",
            w.drives[d].label,
            w.nodes[home].name,
            w.nodes[core].name,
            match &concurrent {
                Ok(o) => format!("意外成功 gen={}", o.summary.generation),
                Err(e) => format!("被拒绝（{e}）"),
            },
            status.code(),
            gen_before,
            meta.commit.generation,
            meta.read_only
        ),
    ))
}

fn copy_dir(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for e in fs::read_dir(src)? {
        let e = e?;
        let to = dst.join(e.file_name());
        if e.file_type()?.is_dir() {
            copy_dir(&e.path(), &to)?;
        } else {
            fs::copy(e.path(), to)?;
        }
    }
    Ok(())
}

/// 防回退探针：保存 U 盘第 N 代的字节级克隆，节点同步生成 N+1 后立即插入克隆盘。
pub fn rollback_probe(w: &mut World, ledger: &mut Ledger, now: u64) -> Result<Vec<Check>> {
    let mut out = vec![];
    let Some(d) = pick_firefly_drive(w, now) else { return Ok(out) };
    let home = w.drives[d].a;
    let op = w.nodes[home].operator;
    let root = w.drives[d].root.clone();
    let clone_parent = w.root.join("probe_clone");
    let clone = clone_parent.join("Firefly_USB_Root");
    let _ = fs::remove_dir_all(&clone_parent);
    copy_dir(&root, &clone)?;
    let gen_clone = inspect_drive(&clone)?.generation;
    let local = w.nodes[home].local_now(now);
    let run = |w: &World, path: &Path| -> Result<world::SyncOutcome> {
        desktop_sync(w.nodes[home].node()?, w.accounts[op].session.as_ref().unwrap(), path, local)
    };
    let first = run(w, &root).context("回退探针前置同步")?;
    ledger.observe(w, home, Some(op), now)?;
    let replay = run(w, &clone);
    let accepted = replay.is_ok();
    out.push(check(
        "P-ROLLBACK-1",
        "防回退与分叉",
        "节点刚写出新一代后立即插入旧代克隆盘",
        if accepted { Status::Known } else { Status::Pass },
        format!(
            "{}：克隆 gen={}，节点同步后真盘 gen={}；克隆盘再同步结果 = {}{}",
            w.drives[d].label,
            gen_clone,
            first.summary.generation,
            match &replay {
                Ok(o) => format!("被接受并分叉出 gen={}", o.summary.generation),
                Err(e) => format!("被拒绝（{e}）"),
            },
            if accepted { "（对应审计 M-USB-2：发布新代后未推进 desktop_volumes 水线）" } else { "" }
        ),
    ));
    // 变体 2：真盘再同步一次（同步开始时水线推进到 N+1），再插入第 N 代克隆
    let _ = fs::remove_dir_all(&clone_parent);
    copy_dir(&root, &clone)?; // 克隆 = N+1
    let second = run(w, &root)?; // 真盘 -> N+2，水线 = N+1
    let third = run(w, &root)?; // 真盘 -> N+3，水线 = N+2
    ledger.observe(w, home, Some(op), now)?;
    let replay2 = run(w, &clone);
    out.push(check(
        "P-ROLLBACK-2",
        "防回退与分叉",
        "已见过更新代际后插入旧代克隆盘",
        if replay2.is_err() { Status::Pass } else { Status::Fail },
        format!(
            "克隆 gen={}，真盘经两次同步至 gen={}→{}；克隆盘同步结果 = {}",
            first.summary.generation,
            second.summary.generation,
            third.summary.generation,
            match &replay2 {
                Ok(o) => format!("被接受 gen={}", o.summary.generation),
                Err(e) => format!("被拒绝（{e}）"),
            }
        ),
    ));
    let _ = fs::remove_dir_all(&clone_parent);
    Ok(out)
}

#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct MemoryProbe {
    pub node: String,
    pub relay_payload_bytes: u64,
    pub drive_payload_bytes: u64,
    pub baseline_rss: u64,
    pub write_rss: u64,
    pub reread_rss: u64,
    pub per_payload_ratio: f64,
    pub est_firefly_512_peak: u64,
    pub est_core_2g_peak: u64,
}

/// 内存峰值探针：在子进程中把骨干节点中转池装入一块新骨干 U 盘（写），再同步一次（全盘读入 + 重写），
/// 与仅解锁的基线进程对比 ru_maxrss，并外推萤火 512 MiB / 骨干 2 GiB 满载时的峰值。
pub fn memory_probe(w: &mut World, ledger: &mut Ledger, now: u64) -> Result<(Check, MemoryProbe)> {
    let mut best = None;
    for &n in &w.core_nodes {
        if !w.nodes[n].up(now) {
            continue;
        }
        let r = world::inspect_relay(&w.nodes[n], now)?;
        if best.map_or(true, |(_, b)| r.payload_bytes > b) {
            best = Some((n, r.payload_bytes));
        }
    }
    let Some((n, relay_bytes)) = best else {
        return Ok((check("P-MEM", "资源与性能", "同步内存峰值", Status::Info, "无在线骨干节点".into()), MemoryProbe::default()));
    };
    let d = w.create_core_drive("PROBE-MEM", n, n)?;
    let root = w.drives[d].root.clone();
    let db = w.nodes[n].db_path.to_string_lossy().to_string();
    let user = w.accounts[w.nodes[n].operator].username.clone();
    let local = w.nodes[n].local_now(now).to_string();
    let (_, base, _) = wait_rss(spawn_child(&["unlock", &db, &user], false)?)?;
    let (ok1, rss1, e1) = wait_rss(spawn_child(&["sync", &db, &user, &root.to_string_lossy(), &local], false)?)?;
    let drive_bytes = inspect_drive(&root)?.payload_bytes;
    let (ok2, rss2, e2) = wait_rss(spawn_child(&["sync", &db, &user, &root.to_string_lossy(), &local], false)?)?;
    w.drives[d].active = false;
    ledger.observe(w, n, Some(w.nodes[n].operator), now)?;
    let peak = rss1.max(rss2);
    let ratio = if drive_bytes > 0 { peak.saturating_sub(base) as f64 / drive_bytes as f64 } else { f64::NAN };
    let mp = MemoryProbe {
        node: w.nodes[n].name.clone(),
        relay_payload_bytes: relay_bytes,
        drive_payload_bytes: drive_bytes,
        baseline_rss: base,
        write_rss: rss1,
        reread_rss: rss2,
        per_payload_ratio: ratio,
        est_firefly_512_peak: base + (ratio.max(0.0) * 512.0 * MIB as f64) as u64,
        est_core_2g_peak: base + (ratio.max(0.0) * 2048.0 * MIB as f64) as u64,
    };
    let status = if !ok1 || !ok2 {
        Status::Fail
    } else if drive_bytes < 32 * MIB {
        Status::Info
    } else if ratio > 1.5 || mp.est_firefly_512_peak > 1_900 * MIB {
        Status::Warn
    } else {
        Status::Pass
    };
    Ok((
        check(
            "P-MEM",
            "资源与性能",
            "满载 U 盘同步内存峰值（子进程 ru_maxrss）",
            status,
            format!(
                "{}：中转池载荷 {:.1} MiB，探针盘载荷 {:.1} MiB；基线 RSS {:.0} MiB，写盘 {:.0} MiB，重读重写 {:.0} MiB；每字节载荷约 {:.2}× 内存；外推萤火 512 MiB 满盘峰值 ≈ {:.0} MiB（X61s 1.9 GiB），骨干 2 GiB ≈ {:.0} MiB（≥8 GB 门槛）{}{}",
                mp.node,
                relay_bytes as f64 / MIB as f64,
                drive_bytes as f64 / MIB as f64,
                base as f64 / MIB as f64,
                rss1 as f64 / MIB as f64,
                rss2 as f64 / MIB as f64,
                ratio,
                mp.est_firefly_512_peak as f64 / MIB as f64,
                mp.est_core_2g_peak as f64 / MIB as f64,
                if e1.trim().is_empty() { String::new() } else { format!("；子进程1错误 {}", e1.trim()) },
                if e2.trim().is_empty() { String::new() } else { format!("；子进程2错误 {}", e2.trim()) }
            ),
        ),
        mp,
    ))
}

/// 在当前代的一个载荷文件（无载荷时为索引流）中翻转 1 字节。
pub fn bit_flip(root: &Path) -> Result<String> {
    let gen = inspect_drive(root)?.generation;
    let gdir = root.join(format!("gen_{gen:06}"));
    let mut target: Option<PathBuf> = None;
    if let Ok(rd) = fs::read_dir(gdir.join("payloads")) {
        'outer: for shard in rd.flatten() {
            if let Ok(files) = fs::read_dir(shard.path()) {
                for f in files.flatten() {
                    target = Some(f.path());
                    break 'outer;
                }
            }
        }
    }
    let target = target.unwrap_or_else(|| gdir.join("meta/index.jsonl"));
    let mut bytes = fs::read(&target)?;
    if bytes.is_empty() {
        return Ok(format!("{} 为空，未翻转", target.display()));
    }
    let pos = bytes.len() / 2;
    bytes[pos] ^= 0x01;
    fs::write(&target, &bytes)?;
    Ok(format!("gen_{gen:06}/{}", target.strip_prefix(&gdir).unwrap_or(&target).display()))
}

/// H-USB-1 专项探针：U 盘上携带 8 条已全员签收的 EVIDENCE 墓碑 + 1 封唯一在途 URGENT CARRY 新信，
/// 同步到全新骨干节点（默认 cold_limit=5），检验新信是否被墓碑占满配额而遭拒收。
pub fn evidence_cold_probe(scratch_root: &Path, now: u64) -> Result<Check> {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use ed25519_dalek::SigningKey;
    use firefly_mail::{
        media::{Snapshot, UsbConfig},
        protocol::{self, Attachment, Body},
    };
    let dir = scratch_root.join("probe_evidence_cold");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    let na = Node::open(dir.join("a.sqlite"))?;
    let sa = na.create_account("a", "alice", PASSWORD)?;
    let id_a = na.create_identity_with_seed(&sa, "Alice")?;
    let mut sec_a = na.identity_secret(&sa, &id_a.pk_fp)?;
    let sk_a = SigningKey::from_bytes(&sec_a[..32].try_into().unwrap());
    sec_a.iter_mut().for_each(|b| *b = 0);

    let nb = Node::open(dir.join("b.sqlite"))?;
    let sb = nb.create_account("b", "bob", PASSWORD)?;
    let id_b = nb.create_identity_with_seed(&sb, "Bob")?;
    na.import_identity(&id_b)?;
    nb.import_identity(&id_a)?;

    let usb = dir.join("usb/Firefly_USB_Root");
    fs::create_dir_all(&usb)?;
    let usb_key = SigningKey::from_bytes(&[71u8; 32]);
    let mut bound = vec![id_a.pk_fp.clone(), id_b.pk_fp.clone()];
    bound.sort();
    let cfg = UsbConfig::signed(&usb_key, "FIREFLY_NODE", 1, bound)?;
    media::publish(&usb, None, Some(&protocol::jcs(&cfg)?), &Snapshot::default(), true, || true)?;

    // 8 封已送达并全员签收的历史信 -> 在 U 盘上全部降级为 EVIDENCE（带完整回执）
    let mut ev_ids = Vec::with_capacity(8);
    for k in 0..8usize {
        let body = Body {
            subject: format!("历史已签收 #{k}"),
            body_markdown: format!("历史邮件 {k}"),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![],
        };
        let (h, pl) = protocol::create_mail(&id_a, &sk_a, &[id_b.clone()], &body, now + k as u64, now + 7 * DAY, "NORMAL")?;
        ev_ids.push(h.mail_id.clone());
        na.compose(&sa, &h, &pl, &body, now + k as u64)?;
    }
    ev_ids.sort();
    desktop_sync(&na, &sa, &usb, now + 100)?;
    desktop_sync(&nb, &sb, &usb, now + 200)?; // Bob 解密并签发 8 份回执
    desktop_sync(&na, &sa, &usb, now + 300)?; // Alice 收到全部回执，盘上 8 封全转 EVIDENCE

    // Alice 新发 1 封唯一在途 URGENT 求救信（确定性确保其 mail_id 排在至少 5 条历史 EVIDENCE 之后，消除随机哈希顺序波动）
    let pivot_id = ev_ids[4].clone();
    let mut attempt = 0u64;
    let (uh, upl, urgent_body) = loop {
        let b = Body {
            subject: format!("紧急求救 URGENT #{attempt}"),
            body_markdown: "唯一在途加急邮件".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![Attachment {
                filename: "sos.txt".into(),
                mime_type: "text/plain".into(),
                size_bytes: 16,
                data_b64: URL_SAFE_NO_PAD.encode(b"SOS URGENT HELP!"),
            }],
        };
        let (h, pl) = protocol::create_mail(&id_a, &sk_a, &[id_b.clone()], &b, now + 400 + attempt, now + 7 * DAY, "URGENT")?;
        attempt += 1;
        if h.mail_id > pivot_id || attempt >= 32 {
            break (h, pl, b);
        }
    };
    na.compose(&sa, &uh, &upl, &urgent_body, now + 400 + attempt)?;
    desktop_sync(&na, &sa, &usb, now + 500)?;

    // 插入全新未见过 Alice 的骨干节点 E（显式压紧 cold_limit=5 以严格检验 8 条 EVIDENCE 不得耗尽配额）
    let ne = Node::open(dir.join("e.sqlite"))?;
    let se = ne.create_account("e", "core_e", PASSWORD)?;
    ne.set_node_role(&se, "CORE_NODE")?;
    let mut pol_e = ne.admin_policy(&se)?;
    pol_e.cold_limit = 5;
    ne.save_policy(&se, &pol_e)?;
    let out = desktop_sync(&ne, &se, &usb, now + 600)?;
    let conn = rusqlite::Connection::open(dir.join("e.sqlite"))?;
    let urgent_admitted: bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM relay WHERE mail_id=?1 AND payload IS NOT NULL)",
        [&uh.mail_id],
        |r| r.get(0),
    )?;
    let _ = fs::remove_dir_all(&dir);
    Ok(check(
        "P-EVIDENCE-COLD",
        "准入与配额",
        "历史 EVIDENCE 墓碑不得耗尽 cold_limit 拒收唯一在途 URGENT 新信",
        if urgent_admitted { Status::Pass } else { Status::Known },
        format!(
            "8 条已完结 EVIDENCE + 1 封 URGENT CARRY 同步至全新骨干节点：admitted={}，rejected='{}'，唯一在途 URGENT 入池={}{}",
            out.summary.admitted,
            out.summary.rejected_summary,
            urgent_admitted,
            if !urgent_admitted { "（对应审计 H-USB-1：import_records 先于回执准入 EVIDENCE 耗尽冷启动配额）" } else { "" }
        ),
    ))
}

/// M-USB-3 专项探针：PUBLIC 邮件因容量预算被骨干盘降级为 EVIDENCE（无 payload）后，
/// 同步至下游节点，检查是否出现「报告 public_received=1 但公共广场实际可见为 0」的幽灵计数。
pub fn public_evidence_probe(scratch_root: &Path, now: u64) -> Result<Check> {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use ed25519_dalek::SigningKey;
    use firefly_mail::{
        media::{Snapshot, UsbConfig},
        protocol::{self, Attachment, Body},
    };
    let dir = scratch_root.join("probe_pub_evidence");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    let n1 = Node::open(dir.join("c1.sqlite"))?;
    let s1 = n1.create_account("c1", "c1", PASSWORD)?;
    n1.set_node_role(&s1, "CORE_NODE")?;
    let id1 = n1.create_identity_with_seed(&s1, "Core1")?;
    let mut sec1 = n1.identity_secret(&s1, &id1.pk_fp)?;
    let sk1 = SigningKey::from_bytes(&sec1[..32].try_into().unwrap());
    sec1.iter_mut().for_each(|b| *b = 0);

    let n2 = Node::open(dir.join("c2.sqlite"))?;
    let s2 = n2.create_account("c2", "c2", PASSWORD)?;
    n2.set_node_role(&s2, "CORE_NODE")?;
    let id2 = n2.create_identity_with_seed(&s2, "Core2")?;
    n1.import_identity(&id2)?;

    // 将骨干盘预算设为允许下限 20 MiB
    let mut pol = n1.admin_policy(&s1)?;
    pol.core_usb_payload_bytes = 20 * MIB;
    n1.save_policy(&s1, &pol)?;

    // 先在 C1 上发 2 封高优 URGENT DIRECT（合计 ~22 MiB > 20 MiB）和 1 封 PUBLIC（1 MiB）
    // 顺序：先发 1 封 PUBLIC，sync 上盘（盘上已有 PUBLIC CARRY），再发 2 封 10.5 MiB URGENT DIRECT，
    // 再次 sync 时 PUBLIC 会被预算降级为 EVIDENCE（无 payload）！
    let pub_raw = vec![b'P'; 512 * 1024];
    let pub_body = Body {
        subject: "社区停水通知".into(),
        body_markdown: "今晚停水".into(),
        reply_to_id: None,
        tags: vec![],
        attachments: vec![Attachment {
            filename: "notice.txt".into(),
            mime_type: "text/plain".into(),
            size_bytes: pub_raw.len() as u64,
            data_b64: URL_SAFE_NO_PAD.encode(&pub_raw),
        }],
    };
    let (ph, ppl) = protocol::create_mail(&id1, &sk1, &[], &pub_body, now, now + 7 * DAY, "NORMAL")?;
    n1.compose(&s1, &ph, &ppl, &pub_body, now)?;

    let usb = dir.join("usb/Firefly_USB_Root");
    fs::create_dir_all(&usb)?;
    let usb_key = SigningKey::from_bytes(&[72u8; 32]);
    let cfg = UsbConfig::signed(&usb_key, "CORE_NODE", 1, vec![])?;
    media::publish(&usb, None, Some(&protocol::jcs(&cfg)?), &Snapshot::default(), true, || true)?;
    n1.authorize_core(&s1, &cfg.usb_uuid)?;
    n2.authorize_core(&s2, &cfg.usb_uuid)?;

    // 第 1 次同步：PUBLIC 先上盘为 CARRY
    desktop_sync(&n1, &s1, &usb, now + 10)?;

    // C1 新增 2 封大体积 URGENT DIRECT（每封编码后 ~9.92 MiB，2 封占 ~19.84 MiB -> 叠加 0.67 MiB PUBLIC 超 20 MiB 压出 PUBLIC）
    let mut big_jpg = vec![0x55u8; 7_800_000];
    big_jpg[..3].copy_from_slice(&[0xff, 0xd8, 0xff]);
    let big_b64 = URL_SAFE_NO_PAD.encode(&big_jpg);
    for k in 0..2usize {
        let db = Body {
            subject: format!("大加急私信 #{k}"),
            body_markdown: "挤占预算".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![Attachment {
                filename: format!("big_{k}.jpg"),
                mime_type: "image/jpeg".into(),
                size_bytes: big_jpg.len() as u64,
                data_b64: big_b64.clone(),
            }],
        };
        let (dh, dpl) = protocol::create_mail(&id1, &sk1, &[id2.clone()], &db, now + 20 + k as u64, now + 7 * DAY, "URGENT")?;
        n1.compose(&s1, &dh, &dpl, &db, now + 20 + k as u64)?;
    }
    let out1 = desktop_sync(&n1, &s1, &usb, now + 30)?;
    // 同步至下游节点 C2
    let out2 = desktop_sync(&n2, &s2, &usb, now + 40)?;
    let visible = n2.public_mail(now + 40)?.len();
    let _ = fs::remove_dir_all(&dir);
    let phantom = out2.summary.public_received > 0 && visible == 0;
    let status = if phantom {
        Status::Known
    } else if out1.summary.deferred == 0 {
        Status::Info
    } else {
        Status::Pass
    };
    Ok(check(
        "P-PUB-EVIDENCE",
        "准入与配额",
        "PUBLIC 邮件降级为 EVIDENCE 后下游节点不得产生幽灵收信计数",
        status,
        format!(
            "上游骨干盘 deferred={}；下游同步报告 public_received={}，实际 public_mail() 可见={} 封{}",
            out1.summary.deferred,
            out2.summary.public_received,
            visible,
            if phantom { "（对应审计 M-USB-3：无载荷 PUBLIC EVIDENCE 写入 public_arrivals 导致幽灵计数）" } else { "" }
        ),
    ))
}

/// H-USB-2 专项探针（macOS realfs）：在真实 64 MiB ExFAT 块设备上连续 3 次无新信同步，
/// 验证双代并存是否触发携带量自我震荡淘汰（如 4→1→0）。
pub fn disk_oscillation_probe(scratch_root: &Path, now: u64) -> Result<Check> {
    if !cfg!(target_os = "macos") {
        return Ok(check("P-DISK-OSC", "介质健康", "有限容量 U 盘双代空间稳定性", Status::Info, "仅 macOS realfs 支持".into()));
    }
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
    use ed25519_dalek::SigningKey;
    use firefly_mail::{
        media::{Snapshot, UsbConfig},
        protocol::{self, Attachment, Body},
    };
    let dir = scratch_root.join("probe_disk_osc");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    let img = crate::realfs::Image::create(&dir, "OSC64", 64, "ExFAT")?;
    let usb = img.mount.join("Firefly_USB_Root");
    fs::create_dir_all(&usb)?;

    let n = Node::open(dir.join("c.sqlite"))?;
    let s = n.create_account("c", "core", PASSWORD)?;
    n.set_node_role(&s, "CORE_NODE")?;
    let id_c = n.create_identity_with_seed(&s, "Core")?;
    let mut sec = n.identity_secret(&s, &id_c.pk_fp)?;
    let sk = SigningKey::from_bytes(&sec[..32].try_into().unwrap());
    sec.iter_mut().for_each(|b| *b = 0);
    let ghost = Node::memory()?;
    let gs = ghost.create_account("g", "ghost", PASSWORD)?;
    let id_g = ghost.create_identity_with_seed(&gs, "Ghost")?;
    n.import_identity(&id_g)?;

    let usb_key = SigningKey::from_bytes(&[73u8; 32]);
    let cfg = UsbConfig::signed(&usb_key, "CORE_NODE", 1, vec![])?;
    media::publish(&usb, None, Some(&protocol::jcs(&cfg)?), &Snapshot::default(), true, || true)?;
    n.authorize_core(&s, &cfg.usb_uuid)?;

    // 4 封各 ~8 MiB 编码载荷（合计 ~32 MiB，约占 64 MiB 盘容量一半 > 1/3 临界线）
    let mut jpg = vec![0x42u8; 6_000_000];
    jpg[..3].copy_from_slice(&[0xff, 0xd8, 0xff]);
    let b64 = URL_SAFE_NO_PAD.encode(&jpg);
    for k in 0..4usize {
        let body = Body {
            subject: format!("有限空间探针 #{k}"),
            body_markdown: "测试双代空间占用".into(),
            reply_to_id: None,
            tags: vec![],
            attachments: vec![Attachment {
                filename: format!("osc_{k}.jpg"),
                mime_type: "image/jpeg".into(),
                size_bytes: jpg.len() as u64,
                data_b64: b64.clone(),
            }],
        };
        let (h, pl) = protocol::create_mail(&id_c, &sk, &[id_g.clone()], &body, now + k as u64, now + 7 * DAY, "NORMAL")?;
        n.compose(&s, &h, &pl, &body, now + k as u64)?;
    }

    let mut carries = Vec::new();
    let mut defs = Vec::new();
    for step in 0..3u64 {
        let o = desktop_sync(&n, &s, &usb, now + 100 + step * 10)?;
        let ins = inspect_drive(&usb)?;
        carries.push(ins.carry);
        defs.push(o.summary.deferred);
    }
    img.detach();
    drop(img);
    let _ = fs::remove_dir_all(&dir);
    let oscillated = carries.len() == 3 && carries[0] > 0 && (carries[1] < carries[0] || carries[2] < carries[0]);
    Ok(check(
        "P-DISK-OSC",
        "介质健康",
        "有限容量实盘（64 MiB ExFAT）连续无新信同步不发生双代自我震荡淘汰",
        if oscillated { Status::Known } else { Status::Pass },
        format!(
            "3 次连续无新信同步盘上 CARRY 变化：{:?}，deferred：{:?}{}",
            carries,
            defs,
            if oscillated { "（对应审计 H-USB-2：disk_budget 未按物理总容量 1/3 封顶，双代并存引发自我淘汰）" } else { "" }
        ),
    ))
}
