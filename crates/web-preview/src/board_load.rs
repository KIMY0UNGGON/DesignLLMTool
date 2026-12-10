use super::*;
use crate::edit::{self, Control};
use std::io::BufRead;
use webview2_com::{ExecuteScriptCompletedHandler, Microsoft::Web::WebView2::Win32::ICoreWebView2};

pub(super) struct Loads {
    requests: Receiver<DltResult<Control>>,
    entry_url: String,
    awaiting: Option<(String, Instant)>,
    current_rev: String,
    scroll: Option<(f64, f64)>,
    /// Edit mode as the desktop last set it. A completed load tells the page this value.
    mode: bool,
    /// Per-session capability nonce embedded in the injected runtime script before page scripts run.
    nonce: String,
}

impl Loads {
    pub(super) fn new(hash: &str, url: &str) -> Self {
        let (tx, requests) = mpsc::sync_channel(1);
        std::thread::spawn(move || {
            for line in std::io::stdin().lock().lines() {
                let control = line.map_err(DltError::from).and_then(|s| edit::parse_control(&s));
                if tx.send(control).is_err() {
                    break;
                }
            }
        });
        Self {
            requests,
            entry_url: url.into(),
            awaiting: Some((hash.into(), Instant::now())),
            current_rev: hash.into(),
            scroll: None,
            mode: false,
            nonce: designllm_contracts::new_id(),
        }
    }

    pub(super) fn nonce(&self) -> &str {
        &self.nonce
    }

    pub(super) fn is_edit_mode(&self) -> bool {
        self.mode
    }

    /// The next control frame. Frames wait while a load is in flight, so a selection restore arrives after its load.
    pub(super) fn next(&self) -> DltResult<Option<Control>> {
        if let Some((_, since)) = &self.awaiting {
            if since.elapsed() > ENVIRONMENT_TIMEOUT {
                return Err(DltError::new(ErrorCode::Unavailable, "web page load timed out"));
            }
            return Ok(None);
        }
        match self.requests.try_recv() {
            Ok(result) => result.map(Some),
            Err(TryRecvError::Empty) => Ok(None),
            Err(TryRecvError::Disconnected) => Err(DltError::new(ErrorCode::Canceled, "desktop closed the web board")),
        }
    }

    /// `edit mode`: the page's runtime is told at once when no load is in flight; otherwise the next completed load tells it.
    /// `rev` is sent only when turning edit mode on so non-edit pages never observe the revision hash.
    pub(super) fn set_mode(&mut self, web: &ICoreWebView2, on: bool) -> DltResult<()> {
        self.mode = on;
        if self.awaiting.is_none() {
            post_message(web, &edit::state_message_for_mode(&self.current_rev, on))?;
        }
        Ok(())
    }

    /// `edit restore`: the selection the page restores, once the page has loaded and edit mode is enabled.
    pub(super) fn restore(&self, web: &ICoreWebView2, json: &str) -> DltResult<()> {
        if !self.mode {
            return Ok(());
        }
        post_message(web, &edit::restore_message(json))
    }

    /// Forwards a page edit message to the desktop as one stdout line.
    pub(super) fn forward(&self, line: &str) -> DltResult<()> {
        let mut out = std::io::stdout().lock();
        writeln!(out, "{line}")?;
        out.flush()?;
        Ok(())
    }

    pub(super) fn prepare(&mut self, url: &str, hash: &str, web: &ICoreWebView2, hwnd: HWND, parent: HWND) -> DltResult<()> {
        self.scroll = None;
        if self.entry_url == url {
            let value = script_result(web, hwnd, Some(parent), "[window.scrollX,window.scrollY]")?;
            self.scroll = scroll_position(&value);
        }
        self.entry_url = url.into();
        self.awaiting = Some((hash.into(), Instant::now()));
        Ok(())
    }

    pub(super) fn completed(
        &mut self,
        success: bool,
        web: &ICoreWebView2,
        hwnd: HWND,
        parent: Option<HWND>,
    ) -> DltResult<()> {
        let Some((hash, _)) = self.awaiting.take() else {
            return Ok(());
        };
        if !success {
            return Err(DltError::new(ErrorCode::Unavailable, "web entry did not load"));
        }
        if let Some((x, y)) = self.scroll.take() {
            let script = format!("window.scrollTo({{left:{x},top:{y},behavior:'instant'}})");
            script_result(web, hwnd, parent, &script)?;
        }
        self.current_rev = hash.clone();
        post_message(web, &edit::state_message_for_mode(&hash, self.mode))?;
        let mut out = std::io::stdout().lock();
        writeln!(out, "loaded {hash}")?;
        out.flush()?;
        Ok(())
    }
}

/// Posts one JSON message to the page. Its runtime reads it from `chrome.webview`'s message event.
fn post_message(web: &ICoreWebView2, json: &str) -> DltResult<()> {
    let text = wide(json);
    unsafe { web.PostWebMessageAsString(PCWSTR(text.as_ptr())) }.map_err(|e| to_dlt(e.into(), ErrorCode::Unavailable))
}

fn script_result(web: &ICoreWebView2, hwnd: HWND, parent: Option<HWND>, script: &str) -> DltResult<String> {
    let (tx, rx) = mpsc::channel();
    let handler = ExecuteScriptCompletedHandler::create(Box::new(move |result, value| {
        let _ = tx.send(result.map(|()| value));
        Ok(())
    }));
    unsafe { web.ExecuteScript(PCWSTR(wide(script).as_ptr()), &handler) }
        .map_err(|e| to_dlt(e.into(), ErrorCode::Unavailable))?;
    pump_until(&rx, Duration::from_secs(2), "scroll position", None, hwnd, parent)
        .map_err(|e| to_dlt(e, ErrorCode::Unavailable))?
        .map_err(|e| to_dlt(e.into(), ErrorCode::Unavailable))
}

fn scroll_position(value: &str) -> Option<(f64, f64)> {
    let (x, y) = value.strip_prefix('[')?.strip_suffix(']')?.split_once(',')?;
    let (x, y) = (x.trim().parse::<f64>().ok()?, y.trim().parse::<f64>().ok()?);
    (x.is_finite() && y.is_finite()).then_some((x, y))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scroll_offsets_must_be_two_finite_numbers() {
        assert_eq!(scroll_position("[-12.5, 360]"), Some((-12.5, 360.0)));
        for bad in ["null", "[0,1,2]", "[Infinity,0]", "[0,1);alert()]"] {
            assert_eq!(scroll_position(bad), None);
        }
    }
}
