use serde::Serialize;
use serde_json::{Map, Value};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

static NEXT_SESSION: AtomicU64 = AtomicU64::new(0);
const TIMELINE_HTML: &[u8] = include_bytes!("ui/report.html");
const SESSION_SNAPSHOT_PLACEHOLDER: &str =
    r#"<script id="session-snapshot" type="application/json"></script>"#;

#[derive(Clone)]
pub(crate) struct SessionLogger {
    inner: Arc<Mutex<SessionDocument>>,
}

#[derive(Serialize)]
pub(crate) struct SessionDocument {
    pub(crate) session_id: String,
    pub(crate) started_at_unix_ms: u128,
    pub(crate) finished_at_unix_ms: Option<u128>,
    pub(crate) status: Option<String>,
    pub(crate) events: Vec<SessionEvent>,
    #[serde(skip)]
    next_event_sequence: u64,
}

#[derive(Serialize)]
pub(crate) struct SessionEvent {
    pub(crate) sequence: u64,
    pub(crate) timestamp_unix_ms: u128,
    pub(crate) stage: String,
    pub(crate) event: String,
    /// Open-ended attributes keep the event envelope stable as new log types
    /// are added. Flattening preserves the existing JSON shape for consumers.
    #[serde(flatten)]
    pub(crate) fields: Map<String, Value>,
}

impl SessionLogger {
    pub(crate) fn new() -> Self {
        let started_at_unix_ms = now_unix_ms();
        let sequence = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
        let session_id = format!(
            "{}-{}-{sequence:04x}",
            started_at_unix_ms,
            std::process::id()
        );
        Self {
            inner: Arc::new(Mutex::new(SessionDocument {
                session_id,
                started_at_unix_ms,
                finished_at_unix_ms: None,
                status: None,
                events: Vec::new(),
                next_event_sequence: 0,
            })),
        }
    }

    pub(crate) fn id(&self) -> String {
        self.lock().session_id.clone()
    }

    // Keeping event fields explicit makes the call sites self-documenting.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn record(
        &self,
        stage: impl Into<String>,
        event: impl Into<String>,
        attempt: Option<usize>,
        elapsed: Option<Duration>,
        details: Option<String>,
        output: Option<String>,
        error: Option<String>,
    ) {
        let mut fields = Map::new();
        if let Some(attempt) = attempt {
            fields.insert("attempt".to_owned(), Value::from(attempt as u64));
        }
        if let Some(elapsed) = elapsed {
            fields.insert(
                "elapsed_ms".to_owned(),
                Value::from(elapsed.as_millis() as u64),
            );
        }
        if let Some(details) = details {
            fields.insert("details".to_owned(), Value::String(details));
        }
        if let Some(output) = output {
            fields.insert("output".to_owned(), Value::String(output));
        }
        if let Some(error) = error {
            fields.insert("error".to_owned(), Value::String(error));
        }
        self.record_with_fields(stage, event, fields);
    }

    /// Records an event with arbitrary JSON attributes in addition to the
    /// common `sequence`, `timestamp_unix_ms`, `stage`, and `event` envelope.
    ///
    /// Envelope keys supplied in `fields` are ignored so callers cannot
    /// accidentally overwrite the logger-assigned identity and timestamp.
    pub(crate) fn record_with_fields(
        &self,
        stage: impl Into<String>,
        event: impl Into<String>,
        mut fields: Map<String, Value>,
    ) {
        for reserved in ["sequence", "timestamp_unix_ms", "stage", "event"] {
            fields.remove(reserved);
        }
        let mut document = self.lock();
        let event = SessionEvent {
            sequence: document.next_event_sequence,
            timestamp_unix_ms: now_unix_ms(),
            stage: stage.into(),
            event: event.into(),
            fields,
        };
        document.next_event_sequence += 1;
        document.events.push(event);
    }

    pub(crate) fn finish(&self, status: &str) {
        let finished_at_unix_ms = now_unix_ms();
        let mut document = self.lock();
        document.finished_at_unix_ms = Some(finished_at_unix_ms);
        document.status = Some(status.to_owned());
    }

    pub(crate) fn persist(&self) -> std::io::Result<PathBuf> {
        self.persist_to(Path::new("sessions"))
    }

    fn persist_to(&self, sessions_root: &Path) -> std::io::Result<PathBuf> {
        let document = {
            let document = self.lock();
            serde_json::to_vec_pretty(&*document).map_err(std::io::Error::other)?
        };
        let session_json = std::str::from_utf8(&document).map_err(std::io::Error::other)?;
        // A '<' inside a JSON string could otherwise terminate the HTML script
        // element early, so escape it before embedding the snapshot.
        let session_json = session_json.replace('<', "\\u003c");
        let timeline_template =
            std::str::from_utf8(TIMELINE_HTML).map_err(std::io::Error::other)?;
        let (timeline_before, timeline_after) = timeline_template
            .split_once(SESSION_SNAPSHOT_PLACEHOLDER)
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "timeline is missing its session snapshot placeholder",
                )
            })?;
        let timeline_html = format!(
            "{timeline_before}<script id=\"session-snapshot\" type=\"application/json\">{session_json}</script>{timeline_after}"
        );
        let session_dir = sessions_root.join(self.id());
        fs::create_dir_all(&session_dir)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&session_dir, fs::Permissions::from_mode(0o700))?;
        }

        let path = session_dir.join("session.json");
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(&document)?;
        file.sync_all()?;

        let timeline_path = session_dir.join("timeline.html");
        let mut timeline_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(timeline_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            timeline_file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        timeline_file.write_all(timeline_html.as_bytes())?;
        timeline_file.sync_all()?;
        Ok(path)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, SessionDocument> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn now_unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_session_events_and_timeline() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionLogger::new();
        let id = session.id();
        session.record(
            "specBuilder",
            "completed",
            Some(2),
            Some(Duration::from_millis(27)),
            None,
            Some("complete </script> generated source".to_owned()),
            None,
        );
        session.record(
            "specBuilder/validation",
            "failed",
            Some(5),
            None,
            None,
            None,
            Some("complete compiler diagnostic with context".to_owned()),
        );
        session.record_with_fields(
            "future_stage",
            "future_event",
            serde_json::json!({
                "custom_metric": 42,
                "context": { "source": "test", "tags": ["new", "log"] },
                "sequence": 999
            })
            .as_object()
            .unwrap()
            .clone(),
        );
        session.finish("succeeded");

        let path = session.persist_to(root.path()).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();

        assert_eq!(path, root.path().join(id).join("session.json"));
        assert_eq!(saved["status"], "succeeded");
        assert_eq!(
            saved["events"][0]["output"],
            "complete </script> generated source"
        );
        assert_eq!(
            saved["events"][1]["error"],
            "complete compiler diagnostic with context"
        );
        assert_eq!(saved["events"][2]["custom_metric"], 42);
        assert_eq!(saved["events"][2]["context"]["tags"][1], "log");
        assert_ne!(saved["events"][2]["sequence"], 999);
        let timeline = fs::read_to_string(path.parent().unwrap().join("timeline.html")).unwrap();
        assert!(!timeline.contains("EventSource"));
        assert!(!timeline.contains("/api/events"));
        let (_, embedded_json) = timeline
            .split_once(r#"<script id="session-snapshot" type="application/json">"#)
            .unwrap();
        let (embedded_json, _) = embedded_json.split_once("</script>").unwrap();
        let embedded: serde_json::Value = serde_json::from_str(embedded_json).unwrap();
        assert_eq!(embedded, saved);
        assert!(timeline.contains(r"\u003c/script> generated source"));
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 2);
    }

    #[test]
    fn each_session_gets_a_distinct_id() {
        assert_ne!(SessionLogger::new().id(), SessionLogger::new().id());
    }
}
