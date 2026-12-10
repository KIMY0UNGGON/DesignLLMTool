//! Ephemeral, per-workspace observations. The GUI reads these on its own worker.
use crate::{frame, pipe, DltResult};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
        Arc, Mutex, OnceLock,
    },
    thread,
    time::{Duration, SystemTime},
};

pub fn settings_path() -> Option<PathBuf> {
    designllm_contracts::local_path::local_app_data_dir().map(|p| p.join("DesignLLMTool").join("settings.json"))
}

pub fn env_override() -> Option<bool> {
    match std::env::var("DESIGNLLM_LIVE_VIEW").as_deref() {
        Ok("1") => Some(true),
        Ok("0") => Some(false),
        _ => None,
    }
}

struct LiveViewCache {
    path: PathBuf,
    stamp: Option<(SystemTime, u64)>,
    enabled: bool,
}

fn live_view_cache() -> &'static Mutex<Option<LiveViewCache>> {
    static CACHE: OnceLock<Mutex<Option<LiveViewCache>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn file_stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?;
    Some((modified, meta.len()))
}

pub fn enabled_at(path: Option<&Path>, forced: Option<bool>) -> bool {
    if let Some(value) = forced {
        return value;
    }
    let Some(path) = path else {
        return false;
    };
    let stamp = file_stamp(path);
    {
        let guard = live_view_cache().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = guard.as_ref() {
            if entry.path == path && entry.stamp == stamp {
                return entry.enabled;
            }
        }
    }
    let parsed = if stamp.is_some() {
        std::fs::read(path).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok())
    } else {
        None
    };
    let enabled = parsed.as_ref().and_then(|v| v["live_view"].as_bool()).unwrap_or(false);
    // Cache only a settled answer: a missing file, or one that was read and parsed. A transient read failure or a
    // half-written file must be retried on the next call even though its timestamp and size have not changed yet.
    if stamp.is_none() || parsed.is_some() {
        let mut guard = live_view_cache().lock().unwrap_or_else(|e| e.into_inner());
        *guard = Some(LiveViewCache { path: path.to_path_buf(), stamp, enabled });
    }
    enabled
}

pub fn enabled() -> bool {
    enabled_at(settings_path().as_deref(), env_override())
}

pub fn show_window(live: bool, server_background: bool, call_background: bool) -> bool {
    live || !(server_background || call_background)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Activity {
    pub method: String,
    pub agent: String,
    pub artifact: String,
    pub title: String,
    pub revision: Option<u64>,
    pub base: Option<u64>,
    pub proposal: Option<String>,
    pub request_id: Option<String>,
    pub ids: Vec<String>,
    pub page: Option<u32>,
    pub operations: Vec<Value>,
    pub range: Option<designllm_contracts::TextRange>,
    pub forced: bool,
    pub failed: bool,
}

impl Activity {
    pub fn from_call(method: &str, agent: &str, args: &Value, result: &Value) -> Self {
        // Validation returns a ChangeResult too, often with the request ID the next apply will commit.
        let committed = method != "changes.validate" && result.get("changed_ids").is_some();
        let id = args
            .get("artifact_id")
            .or(args.get("figure_id"))
            .or(result.get("artifact_id"))
            .or(result.pointer("/artifact/id"))
            .or_else(|| {
                matches!(method, "artifact.open" | "artifact.create" | "artifact.inspect")
                    .then(|| result.get("id"))
                    .flatten()
            });
        let ids = args
            .get("node_ids")
            .or(args.pointer("/selection/node_ids"))
            .or_else(|| committed.then(|| &result["changed_ids"]))
            .or(result.pointer("/selection/node_ids"));
        let mut ids: Vec<_> =
            ids.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
        if let Some(hit) = result.pointer("/hit/node_id").and_then(Value::as_str) {
            ids.push(hit.to_owned());
        }
        let page = args.get("page_index").or(args.get("visible_page")).or(result.get("visible_page"));
        let title = args["path"]
            .as_str()
            .and_then(|p| Path::new(p).file_name()?.to_str())
            .or(result["title"].as_str())
            .or(result.pointer("/artifact/title").and_then(Value::as_str))
            .or(args["title"].as_str());
        Self {
            method: method.into(),
            agent: agent.chars().take(64).collect(),
            artifact: id.and_then(Value::as_str).unwrap_or_default().into(),
            title: title.unwrap_or_default().into(),
            revision: result["revision"].as_u64().or(args["expected_revision"].as_u64()).or(args["revision"].as_u64()),
            base: args["base_revision"]
                .as_u64()
                .or_else(|| result.get("changed_ids").and_then(|_| result["revision"].as_u64()?.checked_sub(1))),
            request_id: if committed || method == "changes.apply" {
                result["request_id"].as_str().map(str::to_owned)
            } else {
                None
            },
            proposal: args["proposal_id"].as_str().map(str::to_owned),
            ids,
            page: page.and_then(Value::as_u64).and_then(|n| n.try_into().ok()),
            operations: if method == "changes.apply" {
                // The feed shows what changed, never a password that the edit used.
                let mut operations = args["operations"].clone();
                designllm_contracts::office_password::redact_passwords(&mut operations);
                operations.as_array().cloned().unwrap_or_default()
            } else {
                Vec::new()
            },
            range: args
                .pointer("/selection/text_range")
                .or(args.pointer("/query/range"))
                .or(result.pointer("/selection/text_range"))
                .and_then(|v| serde_json::from_value(v.clone()).ok()),
            forced: env_override() == Some(true),
            failed: false,
        }
    }
}

fn endpoint(workspace: &Path) -> DltResult<String> {
    let host = pipe::pipe_name_for(workspace)?;
    // Change only the last component so even the short Unix socket name has its own namespace.
    let path = Path::new(&host);
    let file = path.file_name().and_then(|s| s.to_str()).unwrap_or_default();
    let mut chars = file.chars();
    let _ = chars.next();
    let rest = chars.as_str();
    if rest.is_empty() {
        return Err(crate::DltError::invalid("host pipe name has no file component"));
    }
    Ok(path.with_file_name(format!("L{rest}")).to_string_lossy().into_owned())
}

pub fn publisher(workspace: &Path) -> Option<Sender<Activity>> {
    let name = endpoint(workspace).ok()?;
    let (tx, rx) = mpsc::channel::<Activity>();
    thread::Builder::new()
        .name("live-view-send".into())
        .spawn(move || {
            for event in rx {
                let Ok(bytes) = serde_json::to_vec(&event) else { continue };
                let Ok(frame) = frame::encode_frame(&bytes) else { continue };
                let deadline = std::time::Instant::now() + Duration::from_secs(2);
                loop {
                    match pipe::connect_client(&name, deadline.saturating_duration_since(std::time::Instant::now())) {
                        Ok(conn) => {
                            if conn.write_all(&frame, Duration::from_secs(2)).is_ok() {
                                // Keep the client handle open until Windows has delivered even a very short message.
                                let _ = conn.read_some(&mut [0], Duration::from_secs(2));
                            }
                            break;
                        }
                        Err(pipe::ConnectError::NotRunning) if std::time::Instant::now() < deadline => {
                            thread::sleep(Duration::from_millis(25));
                        }
                        Err(_) => break,
                    }
                }
            }
        })
        .ok()?;
    Some(tx)
}

pub struct Subscription(Arc<AtomicBool>);

impl Drop for Subscription {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

pub fn listen(workspace: &Path, mut receive: impl FnMut(Activity) -> bool + Send + 'static) -> io::Result<Subscription> {
    let err = |e: crate::DltError| io::Error::other(e.message);
    let name = endpoint(workspace).map_err(err)?;
    let first = match pipe::create_server_instance(&name, true) {
        Ok(p) => Some(p),
        Err(e) if e.code == crate::ErrorCode::WorkspaceLocked => None,
        Err(e) => return Err(err(e)),
    };
    let stopped = Arc::new(AtomicBool::new(false));
    let stop = stopped.clone();
    thread::Builder::new().name("live-view-receive".into()).spawn(move || {
        let mut server = first;
        while !stop.load(Ordering::Acquire) {
            if server.is_none() {
                // A second window takes over once the window currently watching this workspace closes.
                server = pipe::create_server_instance(&name, true).ok();
                if server.is_none() {
                    thread::sleep(Duration::from_millis(250));
                    continue;
                }
            }
            let conn = server.as_ref().unwrap();
            match conn.wait_for_client(Duration::from_secs(1)) {
                Ok(false) => continue,
                Ok(true) if conn.client_is_current_user().unwrap_or(false) => {
                    let mut decoder = frame::FrameDecoder::new();
                    let mut buf = [0; 16384];
                    loop {
                        match conn.read_some(&mut buf, Duration::from_secs(2)) {
                            Ok(pipe::ReadOutcome::Data(0)) => continue,
                            Ok(pipe::ReadOutcome::Data(n)) => {
                                let Ok(frames) = decoder.push(&buf[..n]) else { break };
                                if let Some(bytes) = frames.first() {
                                    if let Ok(event) = serde_json::from_slice(bytes) {
                                        if !receive(event) {
                                            return;
                                        }
                                        let _ = conn.write_all(&[1], Duration::from_secs(1));
                                    }
                                    break;
                                }
                            }
                            _ => break,
                        }
                    }
                }
                _ => {}
            }
            server = pipe::create_server_instance(&name, false).ok();
        }
    })?;
    Ok(Subscription(stopped))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_pipe_delivers_a_complete_batch_in_order() {
        let workspace = std::env::temp_dir().join(designllm_contracts::new_id());
        let (tx, rx) = mpsc::channel();
        let _subscription = listen(&workspace, move |event| tx.send(event).is_ok()).unwrap();
        let send = publisher(&workspace).unwrap();
        let operations = vec![serde_json::json!({"op":"set_text","node_id":"1!B4","text":"매출".repeat(100)}); 200];
        let args = serde_json::json!({"artifact_id":"book","operations":operations});
        let result = serde_json::json!({"artifact_id":"book","request_id":"request","revision":2});
        send.send(Activity::from_call("changes.apply", "Codex", &args, &result)).unwrap();
        send.send(Activity::from_call("artifact.inspect", "Codex", &args, &result)).unwrap();
        let commit = rx.recv_timeout(Duration::from_secs(8)).unwrap();
        assert_eq!(commit.operations, operations);
        assert_eq!(commit.agent, "Codex");
        assert_eq!(rx.recv_timeout(Duration::from_secs(8)).unwrap().method, "artifact.inspect");
    }
    #[test]
    fn the_activity_feed_never_shows_a_password_used_by_an_office_edit() {
        let args = serde_json::json!({"artifact_id":"book","operations":[{"op":"edit_office_object","object_id":"sheet","edit":{"action":"protect_sheet","password":"pw123","allow":{}}}]});
        let result = serde_json::json!({"artifact_id":"book","request_id":"request","revision":2,"changed_ids":["sheet"]});
        let activity = Activity::from_call("changes.apply", "Codex", &args, &result);
        let shown = serde_json::to_string(&activity.operations).unwrap();
        assert!(!shown.contains("pw123"), "{shown}");
        assert_eq!(activity.operations[0]["edit"]["password"], "[redacted]");
        assert_eq!(activity.operations[0]["edit"]["action"], "protect_sheet");
    }
    #[test]
    fn background_flags_only_hide_the_window_while_live_view_is_off() {
        for server in [true, false] {
            for call in [true, false] {
                assert!(show_window(true, server, call));
                assert_eq!(show_window(false, server, call), !server && !call);
            }
        }
        assert!(!enabled_at(None, None));
        assert!(show_window(enabled_at(None, Some(true)), true, true));
        assert!(!show_window(enabled_at(None, Some(false)), true, true));
    }
}
