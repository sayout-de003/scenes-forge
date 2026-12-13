use std::convert::Infallible;
use std::time::Duration;

use axum::{
    extract::{Path, State},
    response::sse::{Event, KeepAlive, Sse},
};
use futures::Stream;
use tokio_stream::{wrappers::BroadcastStream, StreamExt};

use crate::state::AppState;

fn make_sse_stream(
    state: AppState,
    project_filter: Option<String>,
    job_filter: Option<String>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = state.engine.events_tx.subscribe();
    let stream = BroadcastStream::new(rx).filter_map(move |msg| match msg {
        Ok(ev) => {
            if let Some(ref pf) = project_filter {
                if ev.project_id.as_deref() != Some(pf.as_str()) {
                    return None;
                }
            }
            if let Some(ref jf) = job_filter {
                if ev.job_id.as_deref() != Some(jf.as_str()) {
                    return None;
                }
            }
            let data = serde_json::to_string(&ev).unwrap_or_else(|_| "{}".into());
            Some(Ok(Event::default().event(ev.event_type).data(data)))
        }
        Err(_) => None,
    });

    Sse::new(stream).keep_alive(
        KeepAlive::new()
            .interval(Duration::from_secs(15))
            .text("keepalive"),
    )
}

pub async fn all_events(
    State(state): State<AppState>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    make_sse_stream(state, None, None)
}

pub async fn project_events(
    State(state): State<AppState>,
    Path(project_id): Path<String>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    make_sse_stream(state, Some(project_id), None)
}

pub async fn render_events(
    State(state): State<AppState>,
    Path(job_id): Path<String>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    make_sse_stream(state, None, Some(job_id))
}
