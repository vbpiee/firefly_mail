use super::AppState;
use firefly_mail::{media::{self, Snapshot, UsbConfig}, protocol};
use ed25519_dalek::SigningKey;
use std::{fs, path::{Path, PathBuf}};
use tauri::State;
use zeroize::Zeroizing;

#[tauri::command]
pub async fn choose_folder(#[allow(unused_variables)] window:tauri::WebviewWindow) -> Result<Option<String>, String> {
    #[cfg(feature="gui-acceptance")]
    {
        return crate::gui_acceptance::pick().ok_or_else(|| "fixture_picker 未预设目录".to_string()).map(Some);
    }
    #[cfg(not(feature="gui-acceptance"))]
    {
        let (send,recv)=std::sync::mpsc::channel();
        let dialog_window=window.clone();
        window.run_on_main_thread(move||{let _=send.send(native_folder(dialog_window));}).map_err(|e|e.to_string())?;
        tauri::async_runtime::spawn_blocking(move||recv.recv().map_err(|e|e.to_string())?).await.map_err(|e|e.to_string())?
    }
}

#[cfg(all(not(feature="gui-acceptance"), target_os="macos"))]
fn native_folder(_:tauri::WebviewWindow)->Result<Option<String>,String>{
    use objc2_app_kit::{NSOpenPanel,NSModalResponseOK};
    use objc2_foundation::NSString;
    let panel=NSOpenPanel::openPanel(objc2::MainThreadMarker::new().ok_or("目录选择器需要主线程")?);
    panel.setCanChooseFiles(false);
    panel.setCanChooseDirectories(true);
    panel.setAllowsMultipleSelection(false);
    panel.setMessage(Some(&NSString::from_str("选择 U 盘或客户端分发目录")));
    if panel.runModal()!=NSModalResponseOK {return Ok(None)}
    Ok(panel.URL().and_then(|url|url.path()).map(|path|path.to_string()))
}

#[cfg(all(not(feature="gui-acceptance"), target_os="windows"))]
fn native_folder(window:tauri::WebviewWindow)->Result<Option<String>,String>{
    use windows::Win32::{Foundation::ERROR_CANCELLED,System::Com::{CoCreateInstance,CoTaskMemFree,CLSCTX_INPROC_SERVER},
        UI::Shell::{FileOpenDialog,IFileOpenDialog,FOS_PICKFOLDERS,FOS_FORCEFILESYSTEM,SIGDN_FILESYSPATH}};
    let owner=window.hwnd().map_err(|e|e.to_string())?;
    // The WebView's owning UI thread already has a COM apartment.
    unsafe {
        let dialog:IFileOpenDialog=CoCreateInstance(&FileOpenDialog,None,CLSCTX_INPROC_SERVER).map_err(|e|e.to_string())?;
        let options=dialog.GetOptions().map_err(|e|e.to_string())?;
        dialog.SetOptions(options|FOS_PICKFOLDERS|FOS_FORCEFILESYSTEM).map_err(|e|e.to_string())?;
        if let Err(e)=dialog.Show(Some(owner)){
            if e.code()==windows::core::HRESULT::from_win32(ERROR_CANCELLED.0){return Ok(None)}
            return Err(e.to_string())
        }
        let item=dialog.GetResult().map_err(|e|e.to_string())?;
        let path=item.GetDisplayName(SIGDN_FILESYSPATH).map_err(|e|e.to_string())?;
        let result=path.to_string().map_err(|e|e.to_string());
        CoTaskMemFree(Some(path.as_ptr().cast()));
        result.map(Some)
    }
}

#[cfg(all(not(feature="gui-acceptance"), not(any(target_os="windows",target_os="macos"))))]
fn native_folder(_:tauri::WebviewWindow)->Result<Option<String>,String>{
    use std::process::Command;
    let try_cmd = |prog: &str, args: &[&str]| -> Option<Result<Option<String>, String>> {
        match Command::new(prog).args(args).output() {
            Ok(out) if out.status.success() => {
                let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                Some(Ok(if s.is_empty() { None } else { Some(s) }))
            }
            Ok(out) if out.status.code() == Some(1) => Some(Ok(None)),
            Ok(out) => Some(Err(format!(
                "目录选择器执行失败（{prog}）：{}",
                String::from_utf8_lossy(&out.stderr).trim()
            ))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => Some(Err(format!("无法启动目录选择器（{prog}）：{e}"))),
        }
    };
    if let Some(res) = try_cmd(
        "zenity",
        &["--file-selection", "--directory", "--title=选择 U 盘或客户端分发目录"],
    ) {
        return res;
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
    if let Some(res) = try_cmd(
        "kdialog",
        &["--getexistingdirectory", &home, "--title", "选择 U 盘或客户端分发目录"],
    ) {
        return res;
    }
    Err("未检测到系统目录选择对话框（zenity / kdialog），请安装 zenity 或点击页面中的「手动输入路径…」选择目录".into())
}

fn has_marker(root: &Path) -> bool {
    ["COMMIT.json","COMMIT.prev",".staging",".firefly.lock","gen_000001"].iter()
        .any(|name| fs::symlink_metadata(root.join(name)).is_ok())
}

#[tauri::command]
pub fn usb_location(folder: String) -> Result<(String, bool), String> {
    let root = PathBuf::from(folder);
    if !root.is_dir() {return Err("目录不可用，请重新选择 U 盘".into())}
    let path = if has_marker(&root) || root.ends_with("Firefly_USB_Root") {root} else {root.join("Firefly_USB_Root")};
    let existing = path.try_exists().map_err(|e|e.to_string())?;
    Ok((path.to_string_lossy().into_owned(),existing))
}

#[tauri::command]
pub fn usb_init(path: String, kind: String, state: State<AppState>) -> Result<(),String> {
    let current = state.session.lock().map_err(|e|e.to_string())?;
    let session = current.as_ref().ok_or("账号已锁定")?;
    let node = state.node.lock().map_err(|e|e.to_string())?;
    if kind == "CORE_NODE" && !node.is_admin(session).map_err(|e|e.to_string())? {return Err("需要管理员账号".into())}
    let path = Path::new(&path);
    let parent = path.parent().ok_or("无效目录")?;
    if !path.ends_with("Firefly_USB_Root") || has_marker(parent) {return Err("请选择未初始化的 U 盘".into())}
    #[cfg(not(feature = "gui-acceptance"))]
    {
        let fs_name = media::detect_filesystem_type(parent);
        media::validate_init_filesystem(&kind, fs_name.as_deref())?;
    }
    let key = SigningKey::generate(&mut rand::rngs::OsRng);
    let config = UsbConfig::signed(&key,&kind,1,vec![]).map_err(|e|e.to_string())?;
    let bytes = protocol::jcs(&config).map_err(|e|e.to_string())?;
    if path.try_exists().map_err(|e|e.to_string())? {return Err("该目录已存在，请重新选盘".into())}
    let stage=tempfile::Builder::new().prefix(".firefly-init-").tempdir_in(parent).map_err(|e|e.to_string())?;
    node.register_owned_usb(session,&config.usb_uuid,key.as_bytes()).map_err(|e|e.to_string())?;
    let commit = media::publish(stage.path(),None,Some(&bytes),&Snapshot::default(),true,||true).map_err(|e|e.to_string())?;
    fs::rename(stage.path(),path).map_err(|e|e.to_string())?;
    node.remember_volume_meta(&commit, &config, &bytes).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub fn usb_bind(path: String, uuid: String, mut members: Vec<String>, state: State<AppState>) -> Result<(),String> {
    let current = state.session.lock().map_err(|e|e.to_string())?;
    let session = current.as_ref().ok_or("账号已锁定")?;
    let node = state.node.lock().map_err(|e|e.to_string())?;
    let path = Path::new(&path);
    let old = media::recover_index(path).map_err(|e|e.to_string())?;
    if old.config.usb_uuid != uuid || old.config.usb_type != "FIREFLY_NODE" {return Err("盘标识已变化，请重新选择".into())}
    node.remember_volume_meta(&old.commit, &old.config, &old.config_bytes).map_err(|e|e.to_string())?;
    let secret = Zeroizing::new(node.usb_owner_secret(session,&uuid).map_err(|_|"只有归属账号可更新绑定")?);
    let key = SigningKey::from_bytes(secret.as_slice().try_into().map_err(|_|"无效的管理密钥")?);
    let ids = node.account_identities(session).map_err(|e|e.to_string())?;
    let delegated = node.verified_usb_delegations(session, &uuid).map_err(|e|e.to_string())?;
    if members.iter().any(|fp| !ids.iter().any(|id| &id.pk_fp == fp) && !delegated.iter().any(|(id, _)| &id.pk_fp == fp)) {
        return Err("只能绑定本账号已启用身份或同机已授权代收发的身份".into());
    }
    members.sort();
    members.dedup();
    let config = UsbConfig::signed(&key,"FIREFLY_NODE",old.config.revision.checked_add(1).ok_or("配置版本溢出")?,members).map_err(|e|e.to_string())?;
    let bytes = protocol::jcs(&config).map_err(|e|e.to_string())?;
    let commit = media::publish_streaming(
        path,
        Some(media::PreviousMeta {
            commit: &old.commit,
            config: &old.config,
            config_bytes: &old.config_bytes,
            users: &old.users,
            index: &old.index,
            receipts: &old.receipts,
            payload_lens: &old.payload_lens,
            read_only: old.read_only,
        }),
        Some(&bytes),
        &media::SnapshotMeta {
            users: &old.users,
            index: &old.index,
            receipts: &old.receipts,
            payload_lens: &old.payload_lens,
        },
        |id| Ok(media::PayloadData::CopyFile(media::payload_file_path(&old.gen_dir, id)?)),
        true,
        || true,
        None,
        None,
    )
    .map_err(|e| e.to_string())?;
    node.remember_volume_meta(&commit, &config, &bytes).map_err(|e| e.to_string())?;
    node.set_usb_members(session,&uuid,&config.bound_mail_fps).map_err(|e|e.to_string())
}

#[tauri::command]
pub fn usb_delegate(path: String, uuid: String, fp: String, grant: bool, state: State<AppState>) -> Result<(), String> {
    let current = state.session.lock().map_err(|e| e.to_string())?;
    let session = current.as_ref().ok_or("账号已锁定")?;
    let node = state.node.lock().map_err(|e| e.to_string())?;
    let meta = media::recover_meta(Path::new(&path)).map_err(|e| e.to_string())?;
    if meta.config.usb_uuid != uuid || meta.config.usb_type != "FIREFLY_NODE" {
        return Err("仅同机萤火 U 盘支持代收发委托".into());
    }
    if !meta.read_only {
        node.remember_volume_meta(&meta.commit, &meta.config, &meta.config_bytes).map_err(|e| e.to_string())?;
    }
    if grant {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|e| e.to_string())?
            .as_secs();
        node.grant_usb_delegation(session, &uuid, &fp, now).map_err(|e| e.to_string())
    } else {
        node.revoke_usb_delegation(session, &uuid, &fp).map_err(|e| e.to_string())
    }
}

fn format_capacity(bytes: u64) -> String {
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const KIB: f64 = 1024.0;
    if bytes as f64 >= GIB {
        format!("{:.2} GiB", bytes as f64 / GIB)
    } else if bytes as f64 >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB)
    } else if bytes as f64 >= KIB {
        format!("{:.1} KiB", bytes as f64 / KIB)
    } else {
        format!("{bytes} B")
    }
}

pub(crate) fn check_export_space(available: u64, required_bytes: u64) -> Result<(), String> {
    const SAFETY_MARGIN: u64 = 4 * 1024 * 1024;
    let needed = required_bytes.saturating_add(SAFETY_MARGIN);
    if available < needed {
        return Err(format!(
            "U 盘剩余空间不足：需要约 {}（含 4 MiB 安全余量），当前仅剩 {}",
            format_capacity(needed),
            format_capacity(available)
        ));
    }
    Ok(())
}

pub(crate) fn validate_distribution_manifest(
    names: &std::collections::BTreeSet<&str>,
) -> Result<(), String> {
    for required in [
        "FireflyMail_macOS_Universal.dmg",
        "FireflyMail_Win_Portable.exe",
        "verify.html",
        "INSTALL.md",
    ] {
        if !names.contains(required) {
            return Err(format!("分发包缺少 {required}"));
        }
    }
    Ok(())
}

#[tauri::command]
pub fn export_distribution(source:String,path:String,state:State<AppState>) -> Result<String,String> {
    use base64::{Engine,engine::general_purpose::STANDARD};
    use ed25519_dalek::{Signature,VerifyingKey};
    use sha2::{Digest,Sha256};
    use std::{collections::BTreeSet, fs::File, io};
    let session=state.session.lock().map_err(|e|e.to_string())?;
    session.as_ref().ok_or("账号已锁定")?;
    let root=Path::new(&path);
    media::recover_meta(root).map_err(|e|e.to_string())?;
    let target=root.join("client_installers");
    if target.exists() {return Err("该盘已有 client_installers，请先移走旧分发目录".into())}
    let source=Path::new(&source);
    let manifest=fs::read(source.join("SHA256SUMS.txt")).map_err(|_|"请选择包含 SHA256SUMS.txt 的分发目录")?;
    let signature=fs::read(source.join("SHA256SUMS.sig")).map_err(|e|e.to_string())?;
    let pem=include_str!("../../../distribution/publisher.pem");
    let der=STANDARD.decode(pem.lines().nth(1).ok_or("发布公钥缺失")?).map_err(|e|e.to_string())?;
    let key=VerifyingKey::from_bytes(der[12..].try_into().map_err(|_|"公钥格式错误")?).map_err(|e|e.to_string())?;
    key.verify_strict(&manifest,&Signature::from_slice(&signature).map_err(|e|e.to_string())?).map_err(|_|"发布者签名无效")?;
    let mut entries: Vec<(&str, &str)> = Vec::new();
    let mut names=BTreeSet::new();
    let mut total_bytes: u64 = (manifest.len() + signature.len() + pem.len()) as u64;
    for line in std::str::from_utf8(&manifest).map_err(|e|e.to_string())?.lines() {
        let (digest,name)=line.split_once("  ").ok_or("校验清单格式错误")?;
        if name.starts_with('.') || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) || !names.insert(name) {return Err("清单文件名无效".into())}
        let meta = fs::metadata(source.join(name)).map_err(|e| format!("无法读取分发文件 {name}：{e}"))?;
        total_bytes = total_bytes.checked_add(meta.len()).ok_or("分发包总大小溢出")?;
        entries.push((digest, name));
    }
    validate_distribution_manifest(&names)?;
    let available = media::available_space(root).map_err(|e| format!("无法读取 U 盘剩余容量：{e}"))?;
    check_export_space(available, total_bytes)?;
    let stage=tempfile::Builder::new().prefix(".installers-").tempdir_in(root).map_err(|e|e.to_string())?;
    for (digest, name) in entries {
        let mut input=File::open(source.join(name)).map_err(|e|e.to_string())?;
        let out=stage.path().join(name);
        let mut output=File::create_new(&out).map_err(|e|e.to_string())?;
        io::copy(&mut input,&mut output).map_err(|e|e.to_string())?;
        output.sync_all().map_err(|e|e.to_string())?;
        let mut hash=Sha256::new();
        io::copy(&mut File::open(out).map_err(|e|e.to_string())?,&mut hash).map_err(|e|e.to_string())?;
        if hex::encode(hash.finalize())!=digest {return Err(format!("文件校验失败：{name}"))}
    }
    for (name,bytes) in [("SHA256SUMS.txt",&manifest[..]),("SHA256SUMS.sig",&signature[..]),("publisher.pem",pem.as_bytes())] {
        fs::write(stage.path().join(name),bytes).map_err(|e|e.to_string())?;
    }
    fs::rename(stage.path(),target).map_err(|e|e.to_string())?;
    Ok(format!("安装包、签名清单和安装说明已校验并导出（共 {}）", format_capacity(total_bytes)))
}

#[cfg(test)]
mod tests {
    use super::{check_export_space, validate_distribution_manifest};
    use std::collections::BTreeSet;

    #[test]
    fn rejects_insufficient_usb_space_before_copy() {
        let required = 600 * 1024 * 1024;
        let err = check_export_space(500 * 1024 * 1024, required).unwrap_err();
        assert!(err.contains("剩余空间不足"));
        assert!(check_export_space(700 * 1024 * 1024, required).is_ok());
    }

    #[test]
    fn core_usb_rejects_ntfs_and_allows_exfat() {
        assert!(firefly_mail::media::validate_init_filesystem("CORE_NODE", Some("NTFS")).is_err());
        assert!(firefly_mail::media::validate_init_filesystem("CORE_NODE", Some("exFAT")).is_ok());
        assert!(firefly_mail::media::validate_init_filesystem("FIREFLY_NODE", Some("NTFS")).is_ok());
    }

    #[test]
    fn distribution_manifest_accepts_streamlined_v101_plus_and_legacy_sets() {
        let streamlined: BTreeSet<&str> = [
            "FireflyMail_Win_Portable.exe",
            "FireflyMail_macOS_Universal.dmg",
            "INSTALL.md",
            "LICENSE",
            "verify.html",
        ]
        .into_iter()
        .collect();
        assert!(validate_distribution_manifest(&streamlined).is_ok());

        let mut legacy = streamlined.clone();
        legacy.insert("FireflyMail_Windows_x64_Setup.exe");
        legacy.insert("MicrosoftEdgeWebView2RuntimeInstallerX64.exe");
        assert!(validate_distribution_manifest(&legacy).is_ok());

        let mut missing_dmg = streamlined.clone();
        missing_dmg.remove("FireflyMail_macOS_Universal.dmg");
        let err = validate_distribution_manifest(&missing_dmg).unwrap_err();
        assert!(err.contains("FireflyMail_macOS_Universal.dmg"));

        // Verify the actual release/v1.0.1/SHA256SUMS.txt manifest passes if present in repo.
        let rel = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../release/v1.0.1/SHA256SUMS.txt");
        if let Ok(raw) = std::fs::read_to_string(&rel) {
            let names: BTreeSet<&str> = raw
                .lines()
                .filter_map(|line| line.split_once("  ").map(|(_, name)| name))
                .collect();
            assert!(validate_distribution_manifest(&names).is_ok());
        }
    }
}
