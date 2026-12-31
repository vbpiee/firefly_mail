#![cfg_attr(all(not(debug_assertions), target_os = "windows"), windows_subsystem = "windows")]

use firefly_mail::node::{validate_new_password, AdmissionPolicy, Node, NodeError, Session};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tauri::{Emitter, Manager};
mod usb;
mod mailbox;

struct AppState {
    node: Arc<Mutex<Node>>,
    session: Arc<Mutex<Option<Session>>>,
    data_dir: PathBuf,
    login_cooldowns: Mutex<HashMap<String, Instant>>,
}

fn emit_usb_progress(window: &tauri::WebviewWindow, percent: u8, label: &str) {
    let _ = window.emit(
        "usb-progress",
        serde_json::json!({ "percent": percent, "label": label }),
    );
}

fn unix_now() -> Result<u64, String> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH).map_err(|e| e.to_string())?.as_secs())
}

#[tauri::command]
fn accounts(state: tauri::State<AppState>) -> Result<Vec<String>, String> {
    state.node.lock().map_err(|e| e.to_string())?.account_names().map_err(|e| e.to_string())
}
#[tauri::command]
fn login_lock_remaining(username: String, state: tauri::State<AppState>) -> Result<u64, String> {
    let key = username.trim().to_string();
    if key.is_empty() {
        return Ok(0);
    }
    let mem_rem = {
        let mut map = state.login_cooldowns.lock().map_err(|e| e.to_string())?;
        let now = Instant::now();
        match map.get(&key).copied() {
            Some(until) if until > now => {
                let dur = until.duration_since(now);
                dur.as_secs() + u64::from(dur.subsec_nanos() > 0)
            }
            Some(_) => {
                map.remove(&key);
                0
            }
            None => 0,
        }
    };
    let db_rem = state
        .node
        .lock()
        .map_err(|e| e.to_string())?
        .login_cooldown_remaining(&key, unix_now()?)
        .map_err(|e| e.to_string())?;
    Ok(mem_rem.max(db_rem))
}
#[tauri::command]
fn login(username: String, password: String, state: tauri::State<AppState>) -> Result<serde_json::Value, String> {
    let key = username.trim().to_string();
    {
        let mut map = state.login_cooldowns.lock().map_err(|e| e.to_string())?;
        let now_inst = Instant::now();
        if let Some(until) = map.get(&key).copied() {
            if until > now_inst {
                let dur = until.duration_since(now_inst);
                let secs = dur.as_secs() + u64::from(dur.subsec_nanos() > 0);
                return Err(format!("密码错误次数过多，请等待 {secs} 秒后再试"));
            }
            map.remove(&key);
        }
    }
    let now = unix_now()?;
    let res = {
        let mut current = state.session.lock().map_err(|e| e.to_string())?;
        let node = state.node.lock().map_err(|e| e.to_string())?;
        match node.unlock_guarded(&key, &password, now) {
            Ok((session, previous_failures)) => {
                if let Err(e) = node.process_unlocked(&session, now) {
                    let _ = node.save_report(
                        &session,
                        now,
                        &format!("登录后处理待收队列发生局部异常（已跳过异常信件）：{e}"),
                    );
                }
                *current = Some(session);
                Ok(previous_failures)
            }
            Err(e) => Err(e),
        }
    };
    match res {
        Ok(previous_failures) => {
            if let Ok(mut map) = state.login_cooldowns.lock() {
                map.remove(&key);
            }
            Ok(serde_json::json!({"previous_failures": previous_failures}))
        }
        Err(NodeError::Locked(secs)) => {
            if let Ok(mut map) = state.login_cooldowns.lock() {
                map.insert(key, Instant::now() + Duration::from_secs(secs));
            }
            Err(format!("密码错误次数过多，请等待 {secs} 秒后再试"))
        }
        Err(NodeError::Authentication) => Err("账号或密码错误".into()),
        Err(e) => Err(e.to_string()),
    }
}
#[tauri::command]
fn create_account(username: String, password: String, confirmation: String, state: tauri::State<AppState>) -> Result<(), String> {
    if password != confirmation {return Err("两次输入的密码不一致".into())}
    validate_new_password(&username, &password).map_err(|e| e.to_string())?;
    let mut current = state.session.lock().map_err(|e| e.to_string())?;
    let node = state.node.lock().map_err(|e| e.to_string())?;
    let session = node.create_account(&username, &username, &password).map_err(|e|e.to_string())?;
    *current = Some(session);
    Ok(())
}
#[tauri::command]
fn change_password(
    current_password: String,
    new_password: String,
    confirmation: String,
    state: tauri::State<AppState>,
) -> Result<(), String> {
    if new_password != confirmation {
        return Err("两次输入的新密码不一致".into());
    }
    let session_guard = state.session.lock().map_err(|e| e.to_string())?;
    let session = session_guard.as_ref().ok_or("账号已锁定")?;
    let node = state.node.lock().map_err(|e| e.to_string())?;
    match node.change_password(session, &current_password, &new_password) {
        Ok(()) => Ok(()),
        Err(NodeError::Authentication) => Err("当前密码不正确".into()),
        Err(e) => Err(e.to_string()),
    }
}
#[tauri::command]
fn lock_account(state: tauri::State<AppState>) -> Result<(), String> {
    *state.session.lock().map_err(|e|e.to_string())? = None;
    Ok(())
}
#[tauri::command]
fn archives(origin: String, state: tauri::State<AppState>) -> Result<Vec<serde_json::Value>, String> {
    let session = state.session.lock().map_err(|e|e.to_string())?;
    let session = session.as_ref().ok_or("账号已锁定")?;
    let node = state.node.lock().map_err(|e|e.to_string())?;
    if origin=="PUBLIC" {
        let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e|e.to_string())?.as_secs();
        return node.public_mail(now).map_err(|e|e.to_string())?.into_iter().map(|(h,sender,body,received)|{
            let html=firefly_mail::markdown::render_safe_markdown(&body.body_markdown);
            let is_read=node.is_read(session,&h.mail_id,&sender.pk_fp,"PUBLIC").map_err(|e|e.to_string())?;
            Ok(serde_json::json!({"id":h.mail_id,"kind":"PUBLIC","recipients":[],"sent":h.created_at,"received":received,"owner":sender.pk_fp,"sender":sender,"body":body,"html":html,"delivery":null,"is_read":is_read}))
        }).collect()
    }
    node.account_archives(session, if origin=="OUTBOX" {"SENT"} else {&origin}).map_err(|e|e.to_string())?.into_iter().map(|(id, owner, data)| {
        let value: serde_json::Value = serde_json::from_slice(&data).map_err(|e|e.to_string())?;
        let body = if matches!(origin.as_str(),"SENT"|"OUTBOX") { value.get(1).cloned().ok_or("归档格式错误")? } else { value.clone() };
        let sent=matches!(origin.as_str(),"SENT"|"OUTBOX");
        let (header,received)=if sent {
            (Some(serde_json::from_value::<firefly_mail::protocol::Header>(value[0].clone()).map_err(|e|e.to_string())?),None)
        } else {node.inbox_metadata(session,&id,&owner).map_err(|e|e.to_string())?};
        let delivery=if let Some(h)=header.as_ref().filter(|_|sent){
            Some(serde_json::json!({"expires":h.expires_at,"recipients":node.recipient_status_detailed(session,h).map_err(|e|e.to_string())?}))
        }else{None};
        let sender=if sent {Some(value[2].clone())} else if let Some(h)=&header {
            node.address(&h.sender_fp).map_err(|e|e.to_string())?.map(|v|serde_json::json!(v))
        } else {None};
        let fps=header.as_ref().map(|h|h.recipient_fps.clone()).unwrap_or_else(||vec![owner.clone()]);
        let mut recipients=Vec::new();
        for fp in fps {
            let card=node.address(&fp).map_err(|e|e.to_string())?;
            recipients.push(serde_json::json!({"pk_fp":fp,"nickname":card.map(|id|id.nickname)}));
        }
        let html = firefly_mail::markdown::render_safe_markdown(body["body_markdown"].as_str().unwrap_or(""));
        let is_read = if sent { true } else { node.is_read(session,&id,&owner,"INBOX").map_err(|e|e.to_string())? };
        Ok(serde_json::json!({"id":id,"sent":header.as_ref().map(|h|h.created_at),"kind":header.as_ref().map(|h|h.recipient_type.as_str()).unwrap_or("DIRECT"),"received":received,"recipients":recipients,"owner":owner,"sender":sender,"body":body,"html":html,"delivery":delivery,"is_read":is_read}))
    }).collect()
}

#[tauri::command]
fn identities(state: tauri::State<AppState>) -> Result<Vec<firefly_mail::protocol::PublicIdentity>, String> {
    let session = state.session.lock().map_err(|e|e.to_string())?;
    let node = state.node.lock().map_err(|e|e.to_string())?;
    node.account_identities(session.as_ref().ok_or("账号已锁定")?).map_err(|e|e.to_string())
}

#[tauri::command]
fn new_identity(nickname: String, state: tauri::State<AppState>) -> Result<firefly_mail::protocol::PublicIdentity, String> {
    let session = state.session.lock().map_err(|e|e.to_string())?;
    let node = state.node.lock().map_err(|e|e.to_string())?;
    node.create_identity_with_seed(session.as_ref().ok_or("账号已锁定")?, &nickname).map_err(|e|e.to_string())
}

fn parse_card(text: &str) -> Result<firefly_mail::protocol::PublicIdentity,String> {
    use base64::{Engine,engine::general_purpose::URL_SAFE_NO_PAD};
    use firefly_mail::protocol::{PublicIdentity,fingerprint};
    let id: PublicIdentity = if let Some(raw) = text.strip_prefix("FFCARD://") {
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Card { v:u8, nickname:String, ed25519_pk:String, x25519_pk:String }
        let card:Card = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(raw).map_err(|_|"名片编码无效")?).map_err(|_|"名片内容无效")?;
        if card.v!=31 {return Err("不支持的名片版本".into())}
        let key = |s:&str| -> Result<[u8;32],String> {URL_SAFE_NO_PAD.decode(s).map_err(|_|"公钥编码无效")?.try_into().map_err(|_|"公钥长度错误".into())};
        PublicIdentity{pk_fp:fingerprint(&key(&card.ed25519_pk)?,&key(&card.x25519_pk)?),nickname:card.nickname,ed25519_pk:card.ed25519_pk,x25519_pk:card.x25519_pk}
    } else {serde_json::from_str(text).map_err(|_|"联系人名片无效")?};
    id.validate().map_err(|e|e.to_string())?;
    Ok(id)
}

#[tauri::command]
fn send_message(sender: String, kind: String, recipient: String, subject: String, text: String, attachments: Option<Vec<firefly_mail::protocol::Attachment>>, reply_to_id: Option<String>, ttl_days: Option<u64>, state: tauri::State<AppState>) -> Result<(), String> {
    use zeroize::Zeroize;
    let days = ttl_days.unwrap_or(7);
    if !matches!(days, 3 | 7 | 14) {
        return Err("投递有效期仅支持 3 天、7 天或 14 天".into());
    }
    let session = state.session.lock().map_err(|e|e.to_string())?;
    let session = session.as_ref().ok_or("账号已锁定")?;
    let node = state.node.lock().map_err(|e|e.to_string())?;
    let id = node.account_identities(session).map_err(|e|e.to_string())?.into_iter().find(|i|i.pk_fp==sender).ok_or("找不到发信身份")?;
    let recipients: Vec<firefly_mail::protocol::PublicIdentity> = match kind.as_str() {
        "PUBLIC" if recipient=="Public" => vec![],
        "DIRECT" if !recipient.trim().is_empty() => recipient.lines().map(str::trim).filter(|s|!s.is_empty()).map(parse_card).collect::<Result<_,_>>()?,
        _ => return Err("加密私信须选择收件人，公共邮件须明确发送至 Public".into()),
    };
    for item in &recipients {node.import_identity(item).map_err(|e|e.to_string())?;}
    let mut secret = node.identity_secret(session,&sender).map_err(|e|e.to_string())?;
    let key: [u8;32] = secret.get(..32).ok_or("密钥格式错误")?.try_into().map_err(|_|"密钥格式错误")?;
    let signing = ed25519_dalek::SigningKey::from_bytes(&key);
    secret.zeroize();
    let body = firefly_mail::protocol::Body {subject,body_markdown:text,reply_to_id,tags:vec![],attachments:attachments.unwrap_or_default()};
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e|e.to_string())?.as_secs();
    let expires_at = now.saturating_add(days * 86400);
    let (header,payload)=firefly_mail::protocol::create_mail_with_pow(&id,&signing,&recipients,&body,now,expires_at,"NORMAL",node.outbound_pow_bits().map_err(|e|e.to_string())?).map_err(|e|e.to_string())?;
    node.compose(session,&header,&payload,&body,now).map_err(|e|e.to_string())?;
    if let Err(e) = node.process_unlocked(session, now) {
        let _ = node.save_report(
            session,
            now,
            &format!("发信后本地投递处理发生局部异常：{e}"),
        );
    }
    Ok(())
}

#[tauri::command]
fn usb_inspect(path: String, state: tauri::State<AppState>) -> Result<serde_json::Value,String> {
    let session_guard = state.session.lock().map_err(|e|e.to_string())?;
    let session = session_guard.as_ref().ok_or("账号已锁定")?;
    let found = firefly_mail::media::recover_meta(std::path::Path::new(&path)).map_err(|e|e.to_string())?;
    let node = state.node.lock().map_err(|e|e.to_string())?;
    if !found.read_only {
        node.remember_volume_meta(&found.commit, &found.config, &found.config_bytes).map_err(|e|e.to_string())?;
    }
    let owner = node.usb_owner_secret(session, &found.config.usb_uuid).map(zeroize::Zeroizing::new).is_ok();
    let local_owned = if found.config.usb_type == "FIREFLY_NODE" {
        node.is_local_owned_usb(&found.config.usb_uuid).map_err(|e| e.to_string())?
    } else {
        false
    };
    let delegated_candidates: Vec<serde_json::Value> = if owner && found.config.usb_type == "FIREFLY_NODE" {
        node.verified_usb_delegations(session, &found.config.usb_uuid)
            .map_err(|e| e.to_string())?
            .into_iter()
            .map(|(identity, account)| serde_json::json!({ "identity": identity, "account": account }))
            .collect()
    } else {
        vec![]
    };
    let my_delegated: Vec<String> = if !owner && local_owned && found.config.usb_type == "FIREFLY_NODE" {
        node.account_usb_delegations(session, &found.config.usb_uuid).map_err(|e| e.to_string())?
    } else {
        vec![]
    };
    let free_bytes = firefly_mail::media::available_space(std::path::Path::new(&path)).ok();
    Ok(serde_json::json!({
        "owner": owner,
        "local_owned": local_owned,
        "type": found.config.usb_type,
        "uuid": found.config.usb_uuid,
        "bound": found.config.bound_mail_fps,
        "delegated_candidates": delegated_candidates,
        "my_delegated": my_delegated,
        "generation": found.commit.generation,
        "read_only": found.read_only,
        "free_bytes": free_bytes
    }))
}
#[tauri::command]
async fn usb_receive(
    path: String,
    uuid: Option<String>,
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
) -> Result<String, String> {
    let node_arc = Arc::clone(&state.node);
    let session_arc = Arc::clone(&state.session);
    tauri::async_runtime::spawn_blocking(move || {
        emit_usb_progress(&window, 10, "校验 U 盘快照与访问权限…");
        let session = session_arc.lock().map_err(|e| e.to_string())?;
        let session = session.as_ref().ok_or("账号已锁定")?;
        let node = node_arc.lock().map_err(|e| e.to_string())?;
        let path = std::path::Path::new(&path);
        let meta = firefly_mail::media::recover_meta(path).map_err(|e| e.to_string())?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_secs();
        node.check_volume_access(session, &meta.config)
            .map_err(|e| e.to_string())?;
        if uuid.as_ref().is_some_and(|id| id != &meta.config.usb_uuid) {
            return Err("U 盘已更换，请重新选择".into());
        }
        node.remember_volume_meta(&meta.commit, &meta.config, &meta.config_bytes)
            .map_err(|e| e.to_string())?;
        emit_usb_progress(&window, 30, "扫描并验证 U 盘索引批次…");
        if !node
            .scan_next_batch(path, &meta.commit)
            .map_err(|e| e.to_string())?
        {
            emit_usb_progress(&window, 45, "单批索引较大，等待继续同步剩余批次…");
            return Ok("请继续同步剩余批次".into());
        }
        emit_usb_progress(&window, 50, "流式校验 U 盘邮件索引与载荷…");
        let found = firefly_mail::media::recover_index(path).map_err(|e| e.to_string())?;
        emit_usb_progress(&window, 55, "执行准入检查并写入节点中转池…");
        let core = node.node_role().map_err(|e| e.to_string())? == "CORE_NODE";
        let report = node
            .scan_import_index(path, &found, core, now)
            .map_err(|e| e.to_string())?;
        emit_usb_progress(&window, 78, "解密本账号新邮件并生成回执…");
        let count = match node.process_unlocked(session, now) {
            Ok(n) => n,
            Err(e) => {
                let _ = node.save_report(
                    session,
                    now,
                    &format!("接收后解密待收队列发生局部异常：{e}"),
                );
                0
            }
        };
        emit_usb_progress(&window, 92, "清理过期投递并保存同步报告…");
        if node.clock_is_trusted(now).unwrap_or(false) {
            let _ = node.gc(now, true);
        }
        let pub_note = if report.public_accepted > 0 {
            format!("，公共广场新收 {} 封", report.public_accepted)
        } else {
            String::new()
        };
        let note = format!(
            "从 {} 的第 {} 代接收，{report}，本账号新收 {} 封{pub_note}",
            found.config.usb_uuid, found.commit.generation, count
        );
        node.save_report(session, now, &note)
            .map_err(|e| e.to_string())?;
        emit_usb_progress(&window, 100, "接收完成");
        Ok(note)
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
fn reports(state: tauri::State<AppState>) -> Result<Vec<(u64,String)>,String> {
    let session=state.session.lock().map_err(|e|e.to_string())?;
    let node=state.node.lock().map_err(|e|e.to_string())?;
    node.reports(session.as_ref().ok_or("账号已锁定")?).map_err(|e|e.to_string())
}
#[tauri::command]
fn admin_status(state: tauri::State<AppState>) -> Result<bool,String> {
    let session=state.session.lock().map_err(|e|e.to_string())?;
    let node=state.node.lock().map_err(|e|e.to_string())?;
    node.is_admin(session.as_ref().ok_or("账号已锁定")?).map_err(|e|e.to_string())
}

#[tauri::command]
async fn usb_sync(
    path: String,
    uuid: Option<String>,
    window: tauri::WebviewWindow,
    state: tauri::State<'_, AppState>,
) -> Result<String, String> {
    let node_arc = Arc::clone(&state.node);
    let session_arc = Arc::clone(&state.session);
    tauri::async_runtime::spawn_blocking(move || {
        emit_usb_progress(&window, 8, "校验 U 盘快照与访问权限…");
        let session_guard = session_arc.lock().map_err(|e| e.to_string())?;
        let session = session_guard.as_ref().ok_or("账号已锁定")?;
        let node = node_arc.lock().map_err(|e| e.to_string())?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_secs();
        let path_ref = std::path::Path::new(&path);
        let meta = firefly_mail::media::recover_meta(path_ref).map_err(|e| e.to_string())?;
        node.check_volume_access(session, &meta.config)
            .map_err(|e| e.to_string())?;
        if uuid.as_ref().is_some_and(|id| id != &meta.config.usb_uuid) {
            return Err("U 盘已更换，请重新选择".into());
        }
        node.remember_volume_meta(&meta.commit, &meta.config, &meta.config_bytes)
            .map_err(|e| e.to_string())?;
        emit_usb_progress(&window, 20, "扫描 U 盘待导入索引…");
        if !node
            .scan_next_batch(path_ref, &meta.commit)
            .map_err(|e| e.to_string())?
        {
            emit_usb_progress(&window, 35, "单批索引较大，等待继续同步剩余批次…");
            return Ok("请继续同步剩余批次".into());
        }
        let summary = node
            .sync_volume_with_progress(session, path_ref, now, |pct, label| {
                emit_usb_progress(&window, pct.max(25), label);
            })
            .map_err(|e| e.to_string())?;
        let relay_extra = summary.admitted.saturating_sub(summary.received);
        let relay_note = if relay_extra > 0 {
            format!("（另入池中转 {} 封）", relay_extra)
        } else {
            String::new()
        };
        let reject_note = if !summary.rejected_summary.is_empty() {
            format!("（拒收：{}）", summary.rejected_summary)
        } else {
            String::new()
        };
        let defer_note = if summary.deferred > 0 {
            format!("（容量预算暂缓携带 {} 封）", summary.deferred)
        } else {
            String::new()
        };
        Ok(format!(
            "已提交第 {} 代，发送 {} 封，接收 {} 封{relay_note}{reject_note}{defer_note}",
            summary.generation, summary.sent, summary.received
        ))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
fn authorize_core(path:String,state:tauri::State<AppState>)->Result<String,String> {
    let session=state.session.lock().map_err(|e|e.to_string())?;
    let node=state.node.lock().map_err(|e|e.to_string())?;
    let config=firefly_mail::media::recover_meta(std::path::Path::new(&path)).map_err(|e|e.to_string())?.config;
    if config.usb_type!="CORE_NODE" {return Err("该盘不是骨干 U 盘".into())}
    node.authorize_core(session.as_ref().ok_or("账号已锁定")?,&config.usb_uuid).map_err(|e|e.to_string())?;
    Ok(format!("已授权骨干 U 盘 {}",config.usb_uuid))
}

#[tauri::command]
fn set_role(role:String,state:tauri::State<AppState>)->Result<(),String>{
    let session=state.session.lock().map_err(|e|e.to_string())?;
    let node=state.node.lock().map_err(|e|e.to_string())?;
    node.set_node_role(session.as_ref().ok_or("账号已锁定")?,&role).map_err(|e|e.to_string())
}
#[tauri::command]
fn get_role(state:tauri::State<AppState>)->Result<String,String>{
    let session=state.session.lock().map_err(|e|e.to_string())?;
    session.as_ref().ok_or("账号已锁定")?;
    state.node.lock().map_err(|e|e.to_string())?.node_role().map_err(|e|e.to_string())
}
#[tauri::command]
fn get_policy(state: tauri::State<AppState>) -> Result<AdmissionPolicy, String> {
    let current = state.session.lock().map_err(|e| e.to_string())?;
    let node = state.node.lock().map_err(|e| e.to_string())?;
    node.admin_policy(current.as_ref().ok_or("账号已锁定")?).map_err(|e| e.to_string())
}

#[tauri::command]
fn save_policy(policy: AdmissionPolicy, state: tauri::State<AppState>) -> Result<(), String> {
    let current = state.session.lock().map_err(|e| e.to_string())?;
    let node = state.node.lock().map_err(|e| e.to_string())?;
    node.save_policy(current.as_ref().ok_or("账号已锁定")?, &policy).map_err(|e| e.to_string())
}
#[tauri::command]
fn managed_accounts(state: tauri::State<AppState>) -> Result<Option<Vec<(String, bool)>>, String> {
    let session = state.session.lock().map_err(|e| e.to_string())?;
    let session = session.as_ref().ok_or("账号已锁定")?;
    let node = state.node.lock().map_err(|e| e.to_string())?;
    if !node.is_initial_admin(session).map_err(|e| e.to_string())? { return Ok(None); }
    node.manageable_accounts(session).map(Some).map_err(|e| e.to_string())
}

#[tauri::command]
fn set_account_admin(username: String, enabled: bool, state: tauri::State<AppState>) -> Result<(), String> {
    let session = state.session.lock().map_err(|e| e.to_string())?;
    let node = state.node.lock().map_err(|e| e.to_string())?;
    node.set_account_admin(session.as_ref().ok_or("账号已锁定")?, &username, enabled).map_err(|e| e.to_string())
}

#[tauri::command]
fn get_ui_prefs(state: tauri::State<AppState>) -> Result<serde_json::Value, String> {
    let prefs = state
        .node
        .lock()
        .map_err(|e| e.to_string())?
        .ui_preferences()
        .map_err(|e| e.to_string())?;
    Ok(serde_json::json!({
        "theme": prefs.theme,
        "font_size": prefs.font_size,
        "auto_lock_minutes": prefs.auto_lock_minutes,
        "data_dir": state.data_dir.to_string_lossy(),
    }))
}

#[tauri::command]
fn save_display_prefs(theme: String, font_size: String, state: tauri::State<AppState>) -> Result<(), String> {
    state
        .node
        .lock()
        .map_err(|e| e.to_string())?
        .set_display_preferences(&theme, &font_size)
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn save_auto_lock(minutes: u64, state: tauri::State<AppState>) -> Result<(), String> {
    let session = state.session.lock().map_err(|e| e.to_string())?;
    let node = state.node.lock().map_err(|e| e.to_string())?;
    node.set_auto_lock_minutes(session.as_ref().ok_or("账号已锁定")?, minutes)
        .map_err(|e| e.to_string())
}

#[cfg(feature = "gui-acceptance")]
mod gui_acceptance;
fn main() {
    let builder = tauri::Builder::default();
    #[cfg(feature = "gui-acceptance")]
    let builder = gui_acceptance::install(builder);
    let builder = builder
        .setup(|app| {
            #[cfg(feature = "gui-acceptance")]
            let path = gui_acceptance::fixture();
            #[cfg(not(feature = "gui-acceptance"))]
            let path = app.path().app_data_dir()?;
            std::fs::create_dir_all(&path)?;
            let node = Node::open(path.join("firefly.sqlite"))?;
            app.manage(AppState {
                node: Arc::new(Mutex::new(node)),
                session: Arc::new(Mutex::new(None)),
                data_dir: path,
                login_cooldowns: Mutex::new(HashMap::new()),
            });
            #[cfg(target_os = "linux")]
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.with_webview(|wv| {
                    use webkit2gtk::glib::object::Cast;
                    use webkit2gtk::{
                        DeviceInfoPermissionRequest, PermissionRequestExt, SettingsExt,
                        UserMediaPermissionRequest, WebViewExt,
                    };
                    let inner = wv.inner();
                    if let Some(settings) = inner.settings() {
                        settings.set_enable_media(true);
                        settings.set_enable_media_stream(true);
                        settings.set_enable_mediasource(true);
                    }
                    inner.connect_permission_request(|_wv, request| {
                        if request.downcast_ref::<UserMediaPermissionRequest>().is_some()
                            || request.downcast_ref::<DeviceInfoPermissionRequest>().is_some()
                        {
                            request.allow();
                            true
                        } else {
                            false
                        }
                    });
                });
            }
            Ok(())
        })
        ;
    macro_rules! commands {
        ($($extra:path),*) => {
            tauri::generate_handler![mailbox::import_contact, mailbox::delete_contact, mailbox::unverify_contact, mailbox::contact_verify_history, mailbox::mark_read, mailbox::folder_counts, mailbox::export_mnemonic, mailbox::mark_backed_up, mailbox::export_ffkey, mailbox::restore_mnemonic, mailbox::restore_ffkey, mailbox::delete_identity, mailbox::identity_settings, mailbox::set_identity_active, mailbox::contact_list, mailbox::save_contact, mailbox::decode_card, mailbox::draft_list, mailbox::save_draft, mailbox::delete_draft, mailbox::delete_mail, usb::export_distribution, usb::choose_folder, usb::usb_location, usb::usb_init, usb::usb_bind, usb::usb_delegate, accounts, login_lock_remaining, login, create_account, change_password, lock_account, get_ui_prefs, save_display_prefs, save_auto_lock, archives, identities, new_identity, send_message, usb_inspect, usb_receive, reports, admin_status, usb_sync, authorize_core, set_role, get_role, get_policy, save_policy, managed_accounts, set_account_admin, $($extra),*]
        }
    }
    #[cfg(feature = "gui-acceptance")]
    let builder = builder.invoke_handler(commands!(gui_acceptance::finish_acceptance,gui_acceptance::fixture_picker,gui_acceptance::trace_acceptance,gui_acceptance::sleep_ms));
    #[cfg(not(feature = "gui-acceptance"))]
    let builder = builder.invoke_handler(commands!());
    builder
        .run(tauri::generate_context!()).expect("启动失败");
}
