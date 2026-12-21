use crate::session::{SessionDocument, SessionLogger, SessionUpdate};
use anyhow::{Context, Result};
use axum::{
    Json, Router,
    extract::{Request, State},
    http::{HeaderName, HeaderValue, StatusCode, header},
    middleware::{self, Next},
    response::{
        Html, IntoResponse, Response, Sse,
        sse::{Event, KeepAlive},
    },
    routing::get,
};
use futures_util::stream;
use serde::Serialize;
use std::{
    convert::Infallible,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    time::Duration,
};
use tokio::{
    net::TcpListener,
    sync::{broadcast, oneshot},
    task::JoinHandle,
};

const DEFAULT_PORT: u16 = 4173;
const TIMELINE_HTML: &str = include_str!("ui/timeline.html");

pub(crate) struct ServerHandle {
    shutdown: oneshot::Sender<()>,
    task: JoinHandle<std::io::Result<()>>,
}

pub(crate) async fn start(session: SessionLogger) -> Result<ServerHandle> {
    let port = std::env::var("INDICATOR_AGENT_WEB_PORT")
        .ok()
        .map(|value| {
            value
                .parse::<u16>()
                .context("INDICATOR_AGENT_WEB_PORT debe ser un puerto válido")
        })
        .transpose()?
        .unwrap_or(DEFAULT_PORT);
    let requested_address = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port);
    let listener = TcpListener::bind(requested_address)
        .await
        .with_context(|| format!("no se pudo iniciar la interfaz web en {requested_address}"))?;
    let address = listener.local_addr()?;
    let (shutdown, shutdown_signal) = oneshot::channel();

    let app = Router::new()
        .route("/", get(index))
        .route("/api/session", get(current_session))
        .route("/api/events", get(live_events))
        .with_state(session)
        .layer(middleware::from_fn_with_state(address.port(), local_only));

    let task = tokio::spawn(async move {
        axum::serve(listener, app)
            .with_graceful_shutdown(async {
                let _ = shutdown_signal.await;
            })
            .await
    });

    eprintln!("[indicator-agent] live timeline available at http://{address}/ (loopback only)");
    Ok(ServerHandle { shutdown, task })
}

impl ServerHandle {
    pub(crate) async fn shutdown(self) -> Result<()> {
        let _ = self.shutdown.send(());
        let mut task = self.task;
        match tokio::time::timeout(Duration::from_secs(3), &mut task).await {
            Ok(Ok(Ok(()))) => Ok(()),
            Ok(Ok(Err(error))) => Err(error).context("el servidor web terminó con un error"),
            Ok(Err(error)) => Err(error).context("falló la tarea del servidor web"),
            Err(_) => {
                task.abort();
                let _ = task.await;
                Ok(())
            }
        }
    }
}

async fn index() -> impl IntoResponse {
    let mut response = Html(TIMELINE_HTML).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        HeaderName::from_static("content-security-policy"),
        HeaderValue::from_static("default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'"),
    );
    headers.insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        HeaderName::from_static("x-frame-options"),
        HeaderValue::from_static("DENY"),
    );
    headers.insert(
        HeaderName::from_static("referrer-policy"),
        HeaderValue::from_static("no-referrer"),
    );
    response
}

async fn current_session(State(session): State<SessionLogger>) -> Json<SessionDocument> {
    Json(session.snapshot())
}

async fn live_events(
    State(session): State<SessionLogger>,
) -> Sse<impl futures_util::Stream<Item = std::result::Result<Event, Infallible>>> {
    // Subscribe before taking the snapshot. If an event arrives between these
    // operations it can appear twice, so the UI deduplicates by sequence.
    let receiver = session.subscribe();
    let snapshot = session.snapshot();
    let stream = stream::unfold(
        (receiver, Some(snapshot), session, false),
        |(mut receiver, pending_snapshot, session, finished)| async move {
            if finished {
                return None;
            }
            if let Some(snapshot) = pending_snapshot {
                let event = json_event("snapshot", &snapshot);
                return Some((Ok(event), (receiver, None, session, false)));
            }

            loop {
                match receiver.recv().await {
                    Ok(update) => {
                        let finished = matches!(&update, SessionUpdate::Finished { .. });
                        let event = json_event("update", &update);
                        return Some((Ok(event), (receiver, None, session, finished)));
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        let snapshot = session.snapshot();
                        let event = json_event("snapshot", &snapshot);
                        return Some((Ok(event), (receiver, None, session, false)));
                    }
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            }
        },
    );

    Sse::new(stream).keep_alive(KeepAlive::default())
}

fn json_event<T: Serialize>(name: &str, data: &T) -> Event {
    let data = serde_json::to_string(data).unwrap_or_else(|_| "{}".to_owned());
    Event::default().event(name).data(data)
}

async fn local_only(State(port): State<u16>, request: Request, next: Next) -> Response {
    let host = request
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let allowed_hosts = [
        format!("127.0.0.1:{port}"),
        format!("localhost:{port}"),
        format!("[::1]:{port}"),
    ];

    if !allowed_hosts.iter().any(|allowed| host == *allowed) {
        return StatusCode::FORBIDDEN.into_response();
    }

    let mut response = next.run(request).await;
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response.headers_mut().insert(
        HeaderName::from_static("x-content-type-options"),
        HeaderValue::from_static("nosniff"),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::SessionLogger;
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use tower::ServiceExt;

    #[tokio::test]
    async fn serves_the_timeline_and_current_session() {
        let session = SessionLogger::new();
        session.record("master", "started", None, None, None, None, None);
        let app = test_app(session.clone());

        let response = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header(header::HOST, "127.0.0.1:4173")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let html = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let html = String::from_utf8_lossy(&html);
        assert!(html.contains("Live execution timeline"));
        assert!(html.contains("Abrir session.json"));

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/session")
                    .header(header::HOST, "127.0.0.1:4173")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let json = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        let snapshot: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(snapshot["events"][0]["stage"], "master");
        assert_eq!(snapshot["events"][0]["sequence"], 0);
    }

    #[tokio::test]
    async fn rejects_non_local_hosts() {
        let app = test_app(SessionLogger::new());
        let response = app
            .oneshot(
                Request::builder()
                    .uri("/")
                    .header(header::HOST, "example.com:4173")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    fn test_app(session: SessionLogger) -> Router {
        Router::new()
            .route("/", get(index))
            .route("/api/session", get(current_session))
            .route("/api/events", get(live_events))
            .with_state(session)
            .layer(middleware::from_fn_with_state(4173, local_only))
    }
}
