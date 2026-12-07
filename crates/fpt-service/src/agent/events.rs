//! Agent-side structured event reporting to ProtectManager.

use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::Duration;

use chrono::Utc;
use serde_json::json;

use crate::agent::spec::{EventCallback, TaskEvent};
use crate::job::TaskEventHook;

/// Background reporter that POSTs task events to ProtectManager.
pub struct EventReporter {
    tx: Sender<TaskEvent>,
    handle: Option<thread::JoinHandle<()>>,
}

impl EventReporter {
    pub fn start(callback: EventCallback, task_id: String) -> Self {
        let (tx, rx) = mpsc::channel::<TaskEvent>();
        let url = format!("{}/{}/events", callback.url.trim_end_matches('/'), task_id);
        let handle = thread::Builder::new()
            .name(format!("fpt-agent-events-{task_id}"))
            .spawn(move || {
                let client = match reqwest::blocking::Client::builder()
                    .timeout(Duration::from_secs(5))
                    .build()
                {
                    Ok(client) => client,
                    Err(err) => {
                        log::warn!("event reporter client build failed: {err}");
                        return;
                    }
                };
                for event in rx {
                    let body = json!({ "events": [event] });
                    let mut delivered = false;
                    for attempt in 0..5 {
                        let sent = client
                            .post(&url)
                            .bearer_auth(&callback.token)
                            .json(&body)
                            .send();
                        match sent {
                            Ok(response) if response.status().is_success() => {
                                delivered = true;
                                break;
                            }
                            Ok(response) => {
                                log::warn!(
                                    "event POST {url} returned {} (attempt {})",
                                    response.status(),
                                    attempt + 1
                                );
                            }
                            Err(err) => {
                                log::warn!(
                                    "event POST {url} failed: {err} (attempt {})",
                                    attempt + 1
                                );
                            }
                        }
                        thread::sleep(Duration::from_millis(250));
                    }
                    if !delivered {
                        log::warn!("dropping undeliverable task event for {task_id}");
                    }
                }
            })
            .ok();
        Self { tx, handle }
    }

    /// Return a synchronous event hook for the transfer engine.
    pub fn hook(&self) -> TaskEventHook {
        let tx = self.tx.clone();
        TaskEventHook::new(move |label, level, params| {
            let _ = tx.send(TaskEvent {
                at: Utc::now().to_rfc3339(),
                label: label.to_string(),
                params,
                level,
            });
        })
    }

    /// Flush queued events. The caller must drop all cloned hooks first.
    pub fn finish(mut self) {
        drop(self.tx);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}
