//! Opt-in driver for the real local WKWebView. Not included in normal desktop builds.
use std::{
    env,
    path::PathBuf,
    sync::{Mutex, Once, OnceLock},
    time::Instant,
};
use tauri::{webview::PageLoadEvent, Wry};

static PICK: Mutex<Option<String>> = Mutex::new(None);
static LAST_TRACE: OnceLock<Mutex<(String, Instant)>> = OnceLock::new();
static WATCHDOG: Once = Once::new();

fn last_trace_state() -> &'static Mutex<(String, Instant)> {
    LAST_TRACE.get_or_init(|| Mutex::new(("init".into(), Instant::now())))
}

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
pub fn trace_acceptance(msg: String) {
    eprintln!("[gui-acceptance] {msg}");
    if let Ok(mut guard) = last_trace_state().lock() {
        if guard.0 != msg {
            *guard = (msg, Instant::now());
        }
    }
}

#[tauri::command]
pub async fn sleep_ms(ms: u64) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || {
        std::thread::sleep(std::time::Duration::from_millis(ms));
    })
    .await
    .map_err(|e| e.to_string())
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
        let _ = view.window().set_always_on_top(true);
        let _ = view.window().show();
        let _ = view.set_focus();
        let probe = view.clone();
        WATCHDOG.call_once(|| {
            std::thread::spawn(move || {
                let start = Instant::now();
                let mut ticks: u64 = 0;
                loop {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                    ticks += 1;
                    let _ = probe.eval("window.dispatchEvent(new Event('focus'))");
                    if ticks % 40 == 0 {
                        let (last, idle_secs) = last_trace_state()
                            .lock()
                            .map(|g| (g.0.clone(), g.1.elapsed().as_secs()))
                            .unwrap_or_else(|_| ("poisoned".into(), 0));
                        eprintln!(
                            "[gui-watchdog] t={}s idle={}s last={last}",
                            start.elapsed().as_secs(),
                            idle_secs
                        );
                        let r = probe.eval("window.__TAURI_INTERNALS__.invoke('trace_acceptance', { msg: 'js-pong step=' + (window.__ff_step||'?') + ' in=' + (window.__ff_in||'?') + ' vis=' + document.visibilityState })");
                        eprintln!("[gui-watchdog] eval={r:?}");
                        if idle_secs >= 45 || start.elapsed().as_secs() > 180 {
                            std::thread::sleep(std::time::Duration::from_secs(1));
                            eprintln!("[gui-watchdog] STALLED t={}s idle={}s last={last}", start.elapsed().as_secs(), idle_secs);
                            std::process::exit(124);
                        }
                    }
                }
            });
        });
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
