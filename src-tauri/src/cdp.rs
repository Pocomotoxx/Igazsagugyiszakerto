//! DevTools-protokoll hívások láncolva a böngészőfül WebView2-jén (Windows). A válaszok egy
//! csatornán érkeznek, mert a WebView2 a főszálon hívja vissza; azt nem szabad blokkolni.

#[cfg_attr(not(windows), allow(dead_code))]
pub struct CdpStep {
    pub method: String,
    pub params: String,
    /// A lépés válaszát visszaadjuk (egyébként csak a siker számít).
    pub keep: bool,
}

impl CdpStep {
    pub fn new(method: &str, params: &str, keep: bool) -> Self {
        CdpStep { method: method.to_string(), params: params.to_string(), keep }
    }
}

pub type CdpReceiver = std::sync::mpsc::Receiver<Result<Vec<String>, String>>;

#[cfg(windows)]
fn run_chain(
    core: webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2,
    mut steps: std::collections::VecDeque<CdpStep>,
    mut kept: Vec<String>,
    tx: std::sync::mpsc::Sender<Result<Vec<String>, String>>,
) {
    use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
    use windows::core::HSTRING;
    let Some(step) = steps.pop_front() else {
        let _ = tx.send(Ok(kept));
        return;
    };
    let keep = step.keep;
    let next_core = core.clone();
    let next_tx = tx.clone();
    let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |error, json: String| {
        match error {
            Ok(()) => {
                if keep {
                    kept.push(json);
                }
                run_chain(next_core.clone(), steps, kept, next_tx.clone());
            }
            Err(e) => {
                // a félbemaradt lánc ne hagyja átállítva az oldal megjelenítési módját
                let reset = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
                let _ = unsafe {
                    next_core.CallDevToolsProtocolMethod(
                        &HSTRING::from("Emulation.setEmulatedMedia"),
                        &HSTRING::from(r#"{"media":""}"#),
                        &reset,
                    )
                };
                let _ = next_tx.send(Err(e.to_string()));
            }
        }
        Ok(())
    }));
    let started = unsafe {
        core.CallDevToolsProtocolMethod(&HSTRING::from(step.method.as_str()), &HSTRING::from(step.params.as_str()), &handler)
    };
    if let Err(e) = started {
        let _ = tx.send(Err(e.to_string()));
    }
}

#[cfg(windows)]
pub fn start_chain(webview: &tauri::Webview, steps: Vec<CdpStep>) -> Result<CdpReceiver, String> {
    let (tx, rx) = std::sync::mpsc::channel::<Result<Vec<String>, String>>();
    let queue: std::collections::VecDeque<CdpStep> = steps.into();
    webview
        .with_webview(move |platform| {
            let controller = platform.controller();
            match unsafe { controller.CoreWebView2() } {
                Ok(core) => run_chain(core, queue, Vec::new(), tx),
                Err(e) => {
                    let _ = tx.send(Err(e.to_string()));
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(rx)
}

#[cfg(not(windows))]
pub fn start_chain(_webview: &tauri::Webview, _steps: Vec<CdpStep>) -> Result<CdpReceiver, String> {
    Err("Ez a funkció csak Windows alatt érhető el.".to_string())
}

/// Megvárja a lánc végét (a hívó nem a főszálon van).
pub fn wait(receiver: CdpReceiver) -> Result<Vec<String>, String> {
    receiver
        .recv_timeout(std::time::Duration::from_secs(60))
        .map_err(|_| "A böngésző nem válaszolt időben.".to_string())?
}
