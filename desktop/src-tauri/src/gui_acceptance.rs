//! Opt-in driver for the real local WKWebView. Not included in normal desktop builds.
use std::{env, path::PathBuf};
use tauri::{webview::PageLoadEvent, Wry};

static PICK: std::sync::Mutex<Option<String>>=std::sync::Mutex::new(None);

#[tauri::command]
pub fn fixture_picker(name:String) -> Result<(),String>{
    if !["","mixed","backbone","public","blank"].contains(&name.as_str()){return Err("unknown fixture".into())}
    let base=PathBuf::from(env::var_os("FIREFLY_GUI_MEDIA").ok_or("fixture media")?);
    let path=base.join(&name);
    if name=="blank"{std::fs::create_dir_all(&path).map_err(|e|e.to_string())?;}
    *PICK.lock().unwrap()=Some(path.to_string_lossy().into_owned());
    Ok(())
}
pub fn pick()->Option<String>{PICK.lock().unwrap().take()}

pub fn fixture() -> PathBuf {
    PathBuf::from(env::var_os("FIREFLY_GUI_FIXTURE").expect("isolated fixture directory"))
}

#[tauri::command]
pub fn finish_acceptance(app: tauri::AppHandle, passed: bool, observations: Vec<String>) {
    println!(
        "{}",
        serde_json::json!({"passed": passed, "observations": observations})
    );
    app.exit(if passed { 0 } else { 1 });
}

pub fn install(builder: tauri::Builder<Wry>) -> tauri::Builder<Wry> {
    builder.on_page_load(|view, page| {
        if page.event() != PageLoadEvent::Finished {
            return;
        }
        let mut data: serde_json::Value = serde_json::from_slice(
            &std::fs::read(fixture().join("fixture.json")).expect("fixture manifest"),
        )
        .expect("fixture JSON");
        data["media"] =
            serde_json::Value::String(env::var("FIREFLY_GUI_MEDIA").expect("media directory"));
        let script = format!("({})({data})", include_str!("../../tests/admission.js"));
        view.eval(&script).expect("start UI acceptance");
    })
}
