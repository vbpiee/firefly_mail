use super::{AppState,Node,Session,parse_card};
use firefly_mail::node::ContactVerificationEvent;
use firefly_mail::protocol::PublicIdentity;
use serde_json::Value;
use tauri::State;

fn with_account<T>(state:&AppState, f:impl FnOnce(&Node,&Session)->Result<T,String>)->Result<T,String>{
    let current=state.session.lock().map_err(|e|e.to_string())?;
    let node=state.node.lock().map_err(|e|e.to_string())?;
    f(&node,current.as_ref().ok_or("账号已锁定")?)
}
#[tauri::command]
pub fn decode_card(card:String)->Result<PublicIdentity,String>{parse_card(card.trim())}

#[tauri::command]
pub fn contact_list(state:State<AppState>)->Result<Vec<(PublicIdentity,String,bool)>,String>{
    with_account(&state,|node,s|node.contacts(s).map_err(|e|e.to_string()))
}

#[tauri::command]
pub fn save_contact(card:PublicIdentity,alias:String,verified:bool,method:Option<String>,state:State<AppState>)->Result<(),String>{
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e|e.to_string())?.as_secs();
    with_account(&state,|node,s|node.save_contact_with_audit(s,&card,&alias,verified,method.as_deref(),now).map_err(|e|e.to_string()))
}

#[tauri::command]
pub fn unverify_contact(fp:String,state:State<AppState>)->Result<(),String>{
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e|e.to_string())?.as_secs();
    with_account(&state,|node,s|node.unverify_contact(s,&fp,now).map_err(|e|e.to_string()))
}

#[tauri::command]
pub fn contact_verify_history(fp:String,state:State<AppState>)->Result<Vec<ContactVerificationEvent>,String>{
    with_account(&state,|node,s|node.contact_verification_history(s,&fp).map_err(|e|e.to_string()))
}

#[tauri::command]
pub fn draft_list(state:State<AppState>)->Result<Vec<(String,Value)>,String>{
    with_account(&state,|node,s|node.drafts(s).map_err(|e|e.to_string())?.into_iter().map(|(id,data)|Ok((id,serde_json::from_slice(&data).map_err(|e|e.to_string())?))).collect())
}

#[tauri::command]
pub fn save_draft(id:String,draft:Value,state:State<AppState>)->Result<(),String>{
    with_account(&state,|node,s|node.save_draft(s,&id,&serde_json::to_vec(&draft).map_err(|e|e.to_string())?).map_err(|e|e.to_string()))
}

#[tauri::command]
pub fn delete_draft(id:String,state:State<AppState>)->Result<(),String>{
    with_account(&state,|node,s|node.delete_draft(s,&id).map_err(|e|e.to_string()))
}

#[tauri::command]
pub fn delete_mail(id:String,owner:String,origin:String,state:State<AppState>)->Result<(),String>{
    with_account(&state,|node,s|node.delete_archive(s,&id,&owner,&origin).map_err(|e|e.to_string()))
}

#[tauri::command]
pub fn identity_settings(state:State<AppState>)->Result<Vec<(PublicIdentity,bool,bool,bool)>,String>{
    with_account(&state,|node,s|node.identity_settings(s).map_err(|e|e.to_string()))
}
#[tauri::command]
pub fn set_identity_active(fp:String,active:bool,state:State<AppState>)->Result<(),String>{
    with_account(&state,|node,s|node.set_identity_active(s,&fp,active).map_err(|e|e.to_string()))
}

#[tauri::command]
pub fn delete_identity(fp:String,state:State<AppState>)->Result<(),String>{
    with_account(&state,|node,s|node.delete_identity(s,&fp).map_err(|e|e.to_string()))
}

#[tauri::command]
pub fn delete_contact(fp:String,state:State<AppState>)->Result<(),String>{
    with_account(&state,|node,s|node.delete_contact(s,&fp).map_err(|e|e.to_string()))
}

#[tauri::command]
pub fn mark_read(id:String,owner:String,origin:String,state:State<AppState>)->Result<(),String>{
    with_account(&state,|node,s|node.mark_read(s,&id,&owner,&origin).map_err(|e|e.to_string()))
}

#[tauri::command]
pub fn export_mnemonic(fp:String,state:State<AppState>)->Result<Option<String>,String>{
    with_account(&state,|node,s|node.export_identity_mnemonic(s,&fp).map_err(|e|e.to_string()))
}

#[tauri::command]
pub fn mark_backed_up(fp:String,state:State<AppState>)->Result<(),String>{
    with_account(&state,|node,s|node.mark_identity_backed_up(s,&fp).map_err(|e|e.to_string()))
}

#[tauri::command]
pub fn export_ffkey(fp:String,passphrase:String,state:State<AppState>)->Result<String,String>{
    with_account(&state,|node,s|node.export_identity_ffkey(s,&fp,&passphrase).map_err(|e|e.to_string()))
}

#[tauri::command]
pub fn restore_mnemonic(nickname:String,words:String,state:State<AppState>)->Result<PublicIdentity,String>{
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e|e.to_string())?.as_secs();
    with_account(&state,|node,s|node.restore_identity_from_mnemonic(s,&nickname,&words,now).map_err(|e|e.to_string()))
}

#[tauri::command]
pub fn restore_ffkey(payload:String,passphrase:String,nickname:Option<String>,state:State<AppState>)->Result<PublicIdentity,String>{
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e|e.to_string())?.as_secs();
    with_account(&state,|node,s|node.restore_identity_from_ffkey(s,&payload,&passphrase,nickname.as_deref(),now).map_err(|e|e.to_string()))
}

#[tauri::command]
pub fn folder_counts(state:State<AppState>)->Result<Value,String>{
    let now=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e|e.to_string())?.as_secs();
    with_account(&state,|node,s|{
        let inbox_rows=node.account_archives(s,"INBOX").map_err(|e|e.to_string())?;
        let inbox=inbox_rows.len();
        let mut inbox_unread=0usize;
        for (id,owner,_data) in inbox_rows {
            if !node.is_read(s,&id,&owner,"INBOX").map_err(|e|e.to_string())? {
                inbox_unread+=1;
            }
        }
        let sent_rows=node.account_archives(s,"SENT").map_err(|e|e.to_string())?;
        let sent=sent_rows.len();
        let mut outbox=0usize;
        for (_id,_owner,data) in sent_rows {
            if let Ok(value)=serde_json::from_slice::<Value>(&data) {
                if let Ok(h)=serde_json::from_value::<firefly_mail::protocol::Header>(value[0].clone()) {
                    if h.expires_at>now && node.recipient_status(s,&h).map_err(|e|e.to_string())?.iter().any(|(_,ok,written)| !ok && !written) {
                        outbox+=1;
                    }
                }
            }
        }
        let drafts=node.drafts(s).map_err(|e|e.to_string())?.len();
        let public=node.public_mail(now).map_err(|e|e.to_string())?.len();
        Ok(serde_json::json!({"inbox":inbox,"inbox_unread":inbox_unread,"outbox":outbox,"sent":sent,"drafts":drafts,"public":public}))
    })
}

#[tauri::command]
pub fn import_contact(card:PublicIdentity,state:State<AppState>)->Result<(),String>{
    with_account(&state,|node,s|{
        if !node.contacts(s).map_err(|e|e.to_string())?.iter().any(|(id,_,_)|id.pk_fp==card.pk_fp){
            node.save_contact(s,&card,"",false).map_err(|e|e.to_string())?;
        }
        Ok(())
    })
}
