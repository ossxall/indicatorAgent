use serde::Serialize;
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

#[derive(Clone)]
pub(crate) struct SessionLogger {
    inner: Arc<Mutex<SessionDocument>>,
}

#[derive(Serialize)]
struct SessionDocument {
    session_id: String,
    started_at_unix_ms: u128,
    finished_at_unix_ms: Option<u128>,
    status: Option<String>,
    events: Vec<SessionEvent>,
}

#[derive(Serialize)]
struct SessionEvent {
    timestamp_unix_ms: u128,
    stage: String,
    event: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    attempt: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    elapsed_ms: Option<u128>,
    #[serde(skip_serializing_if = "Option::is_none")]
    details: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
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
        self.lock().events.push(SessionEvent {
            timestamp_unix_ms: now_unix_ms(),
            stage: stage.into(),
            event: event.into(),
            attempt,
            elapsed_ms: elapsed.map(|duration| duration.as_millis()),
            details,
            output,
            error,
        });
    }

    pub(crate) fn finish(&self, status: &str) {
        let mut document = self.lock();
        document.finished_at_unix_ms = Some(now_unix_ms());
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
    fn persists_all_events_in_one_session_file() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionLogger::new();
        let id = session.id();
        session.record(
            "specBuilder",
            "completed",
            Some(2),
            Some(Duration::from_millis(27)),
            None,
            Some("complete generated source".to_owned()),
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
        session.finish("succeeded");

        let path = session.persist_to(root.path()).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();

        assert_eq!(path, root.path().join(id).join("session.json"));
        assert_eq!(saved["status"], "succeeded");
        assert_eq!(saved["events"][0]["output"], "complete generated source");
        assert_eq!(
            saved["events"][1]["error"],
            "complete compiler diagnostic with context"
        );
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn each_session_gets_a_distinct_id() {
        assert_ne!(SessionLogger::new().id(), SessionLogger::new().id());
    }
}
