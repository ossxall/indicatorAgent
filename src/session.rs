use serde::Serialize;
use serde_json::{Map, Value};
use std::{
    fs::{self, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

static NEXT_SESSION: AtomicU64 = AtomicU64::new(0);
static NEXT_STAGING_DIRECTORY: AtomicU64 = AtomicU64::new(0);
const TIMELINE_HTML: &[u8] = include_bytes!("report/report.html");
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
        let mut document = self.lock();
        document.finished_at_unix_ms = Some(now_unix_ms());
        document.status = Some(status.to_owned());
    }

    pub(crate) fn persist(&self) -> std::io::Result<PathBuf> {
        self.persist_to(Path::new("sessions"))
    }

    pub(crate) fn write_spec(&self, specification: &str) -> std::io::Result<PathBuf> {
        self.write_spec_in(Path::new("sessions"), specification)
    }

    pub(crate) fn prepare_indicator_dir(&self) -> std::io::Result<PathBuf> {
        self.prepare_indicator_dir_in(Path::new("sessions"))
    }

    pub(crate) fn prepare_quick_edit_session(
        &self,
        contract_source: &str,
    ) -> std::io::Result<(PathBuf, PathBuf, PathBuf)> {
        self.prepare_quick_edit_session_in(Path::new("sessions"), contract_source)
    }

    fn write_spec_in(&self, sessions_root: &Path, specification: &str) -> std::io::Result<PathBuf> {
        fs::create_dir_all(sessions_root)?;
        let session_dir = sessions_root.join(self.id());
        create_private_directory(&session_dir)?;
        let spec_path = session_dir.join("spec.md");
        if let Err(error) = write_private_file(&spec_path, specification.as_bytes()) {
            let _ = fs::remove_dir(&session_dir);
            return Err(error);
        }
        Ok(spec_path)
    }

    fn prepare_indicator_dir_in(&self, sessions_root: &Path) -> std::io::Result<PathBuf> {
        let session_dir = sessions_root.join(self.id());
        if !session_dir.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "the session directory must exist before preparing its indicator directory",
            ));
        }
        let indicator_dir = session_dir.join("indicator");
        create_private_directory(&indicator_dir)?;
        Ok(indicator_dir)
    }

    fn prepare_quick_edit_session_in(
        &self,
        sessions_root: &Path,
        contract_source: &str,
    ) -> std::io::Result<(PathBuf, PathBuf, PathBuf)> {
        fs::create_dir_all(sessions_root)?;
        let session_dir = sessions_root.join(self.id());
        create_private_directory(&session_dir)?;
        let indicator_dir = session_dir.join("indicator");
        if let Err(error) = create_private_directory(&indicator_dir) {
            let _ = fs::remove_dir(&session_dir);
            return Err(error);
        }

        let input_path = indicator_dir.join("contract.input.ts");
        let output_path = indicator_dir.join("contract.ts");
        if let Err(error) = write_private_file(&input_path, contract_source.as_bytes()) {
            let _ = fs::remove_dir_all(&session_dir);
            return Err(error);
        }

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&input_path, fs::Permissions::from_mode(0o400))?;
        }

        Ok((indicator_dir, input_path, output_path))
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
        fs::create_dir_all(sessions_root)?;

        // Publish the JSON and HTML together by preparing both in a private
        // directory and atomically renaming that directory into place.
        let staging = create_staging_directory(sessions_root)?;
        write_private_file(&staging.path.join("session.json"), &document)?;
        write_private_file(
            &staging.path.join("timeline.html"),
            timeline_html.as_bytes(),
        )?;

        let session_dir = sessions_root.join(self.id());
        if session_dir.join("indicator").is_dir() || session_dir.join("spec.md").is_file() {
            publish_session_files(&staging.path, &session_dir)?;
        } else {
            fs::rename(&staging.path, &session_dir)?;
        }
        let path = session_dir.join("session.json");
        Ok(path)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, SessionDocument> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

fn publish_session_files(staging: &Path, session_dir: &Path) -> io::Result<()> {
    let session_json = session_dir.join("session.json");
    let timeline_html = session_dir.join("timeline.html");
    fs::rename(staging.join("session.json"), &session_json)?;
    if let Err(error) = fs::rename(staging.join("timeline.html"), &timeline_html) {
        let _ = fs::remove_file(session_json);
        return Err(error);
    }
    fs::remove_dir(staging)
}

struct StagingDirectory {
    path: PathBuf,
}

impl Drop for StagingDirectory {
    fn drop(&mut self) {
        // On success the directory has already been renamed. On any failure,
        // remove only the unique staging directory created by this call.
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn create_staging_directory(sessions_root: &Path) -> io::Result<StagingDirectory> {
    for _ in 0..100 {
        let sequence = NEXT_STAGING_DIRECTORY.fetch_add(1, Ordering::Relaxed);
        let path = sessions_root.join(format!(
            ".session-{}-{sequence:016x}.tmp",
            std::process::id()
        ));
        match create_private_directory(&path) {
            Ok(()) => return Ok(StagingDirectory { path }),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate a unique session staging directory",
    ))
}

fn create_private_directory(path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        let mut builder = fs::DirBuilder::new();
        builder.mode(0o700).create(path)
    }
    #[cfg(not(unix))]
    {
        fs::create_dir(path)
    }
}

fn write_private_file(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let mut file = options.open(path)?;
    if let Err(error) = file.write_all(contents).and_then(|()| file.sync_all()) {
        drop(file);
        let _ = fs::remove_file(path);
        return Err(error);
    }
    Ok(())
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
            "specIndicator",
            "completed",
            Some(2),
            Some(Duration::from_millis(27)),
            None,
            Some("complete </script> generated specification".to_owned()),
            None,
        );
        session.record(
            "master",
            "failed",
            Some(5),
            None,
            None,
            None,
            Some("complete diagnostic with context".to_owned()),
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
            "complete </script> generated specification"
        );
        assert_eq!(
            saved["events"][1]["error"],
            "complete diagnostic with context"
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
        assert!(timeline.contains(r"\u003c/script> generated specification"));
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 2);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(path.parent().unwrap())
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o077,
                0
            );
            for file in ["session.json", "timeline.html"] {
                assert_eq!(
                    fs::metadata(path.parent().unwrap().join(file))
                        .unwrap()
                        .permissions()
                        .mode()
                        & 0o077,
                    0
                );
            }
        }
    }

    #[test]
    fn failed_publish_cleans_up_staging_directory() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionLogger::new();
        let session_dir = root.path().join(session.id());
        fs::create_dir(&session_dir).unwrap();
        fs::write(session_dir.join("existing"), b"keep").unwrap();

        assert!(session.persist_to(root.path()).is_err());
        assert_eq!(fs::read(session_dir.join("existing")).unwrap(), b"keep");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
        assert_eq!(fs::read_dir(&session_dir).unwrap().count(), 1);
    }

    #[test]
    fn persists_session_logs_alongside_the_specification() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionLogger::new();
        let session_id = session.id();
        let specification = "# RSI\n\n## Calculation Logic\nUse close prices.";
        let spec_path = session.write_spec_in(root.path(), specification).unwrap();
        assert_eq!(spec_path, root.path().join(&session_id).join("spec.md"));

        session.finish("succeeded");
        session.persist_to(root.path()).unwrap();

        let session_dir = root.path().join(session_id);
        assert_eq!(
            fs::read_to_string(session_dir.join("spec.md")).unwrap(),
            specification
        );
        assert!(session_dir.join("session.json").is_file());
        assert!(session_dir.join("timeline.html").is_file());
    }

    #[test]
    fn prepares_private_indicator_directory_and_preserves_it_with_session_logs() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionLogger::new();
        let session_id = session.id();
        session.write_spec_in(root.path(), "# RSI").unwrap();

        let indicator_dir = session.prepare_indicator_dir_in(root.path()).unwrap();
        assert_eq!(
            indicator_dir,
            root.path().join(&session_id).join("indicator")
        );
        fs::write(indicator_dir.join("index.ts"), "export const value = 1;\n").unwrap();

        session.finish("succeeded");
        session.persist_to(root.path()).unwrap();

        assert_eq!(
            fs::read_to_string(
                root.path()
                    .join(session_id)
                    .join("indicator")
                    .join("index.ts")
            )
            .unwrap(),
            "export const value = 1;\n"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(indicator_dir).unwrap().permissions().mode() & 0o077,
                0
            );
        }
    }

    #[test]
    fn quick_edit_session_preserves_input_and_output_as_private_artifacts() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionLogger::new();
        let source = "\nexport function run(context) { return context; }\n";

        let (indicator_dir, input_path, output_path) = session
            .prepare_quick_edit_session_in(root.path(), source)
            .unwrap();
        assert_eq!(fs::read(&input_path).unwrap(), source.as_bytes());
        assert!(!output_path.exists());
        assert_eq!(
            indicator_dir,
            root.path().join(session.id()).join("indicator")
        );

        write_private_file(&output_path, b"edited source").unwrap();
        session.finish("succeeded");
        let persisted = session.persist_to(root.path()).unwrap();
        assert!(persisted.parent().unwrap().join("timeline.html").is_file());
        assert_eq!(fs::read(&input_path).unwrap(), source.as_bytes());
        assert_eq!(fs::read_to_string(&output_path).unwrap(), "edited source");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&input_path).unwrap().permissions().mode() & 0o777,
                0o400
            );
            assert_eq!(
                fs::metadata(&output_path).unwrap().permissions().mode() & 0o077,
                0
            );
        }
    }

    #[test]
    fn does_not_overwrite_an_existing_session_directory_when_writing_spec() {
        let root = tempfile::tempdir().unwrap();
        let session = SessionLogger::new();
        let session_dir = root.path().join(session.id());
        fs::create_dir(&session_dir).unwrap();
        fs::write(session_dir.join("existing"), b"keep").unwrap();

        assert!(session.write_spec_in(root.path(), "# New spec").is_err());
        assert_eq!(fs::read(session_dir.join("existing")).unwrap(), b"keep");
        assert!(!session_dir.join("spec.md").exists());
    }

    #[test]
    fn each_session_gets_a_distinct_id() {
        assert_ne!(SessionLogger::new().id(), SessionLogger::new().id());
    }
}
