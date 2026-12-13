use std::time::Duration;

use chrono::Utc;
use tokio::sync::broadcast;
use tracing::{info, warn};

use sceneforge_storage::Database;

use crate::scheduler::SchedulerEvent;

/// Spawn a bounded background watchdog that marks stale workers offline and reassigns their active jobs.
pub fn spawn_recovery_watchdog(
    db: Database,
    events_tx: broadcast::Sender<SchedulerEvent>,
    heartbeat_timeout: Duration,
    poll_interval: Duration,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(poll_interval);
        loop {
            ticker.tick().await;
            let cutoff = Utc::now()
                - chrono::Duration::from_std(heartbeat_timeout)
                    .unwrap_or_else(|_| chrono::Duration::seconds(45));
            match db.mark_stale_workers_offline(cutoff).await {
                Ok(offline_ids) => {
                    for wid in offline_ids {
                        warn!(worker_id = %wid, "Worker heartbeat expired; marking offline and reassigning jobs");
                        match db.reassign_jobs_for_worker(&wid).await {
                            Ok(reassigned) => {
                                for jid in reassigned {
                                    info!(job_id = %jid, worker_id = %wid, "Reassigned render job");
                                    let _ = events_tx.send(SchedulerEvent {
                                        project_id: None,
                                        job_id: Some(jid),
                                        event_type: "job.reassigned".into(),
                                        payload: serde_json::json!({ "previous_worker": wid }),
                                    });
                                }
                            }
                            Err(e) => warn!(error = %e, "Failed to reassign jobs for offline worker"),
                        }
                    }
                }
                Err(e) => warn!(error = %e, "Worker watchdog tick failed"),
            }
        }
    })
}
