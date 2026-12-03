use std::collections::VecDeque;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::time::{SystemTime, UNIX_EPOCH};

use windows_sys::Win32::Foundation::WAIT_TIMEOUT;
use windows_sys::Win32::Storage::FileSystem::SYNCHRONIZE;
use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};

use crate::broker::{CLIENT_READY, SUBMIT_TOOL, short_text};
use crate::{ClientRequest, ToolResult};

const MAX_RECENT: usize = 24;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestOutcome {
    Complete,
    ReviewPending,
    Denied,
    Failed,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestEvent {
    pub sequence: u64,
    pub at_ms: i64,
    pub client: String,
    pub request_id: Option<String>,
    pub tool: String,
    pub outcome: RequestOutcome,
    pub review_id: Option<i64>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActivitySnapshot {
    pub running: bool,
    pub clients: Vec<String>,
    pub requests: Vec<RequestEvent>,
    pub latest_review_id: i64,
}

#[derive(Default)]
pub(crate) struct Activity {
    clients: Vec<Client>,
    requests: VecDeque<RequestEvent>,
    sequence: u64,
    latest_review_id: i64,
}

struct Client {
    pid: u32,
    process: OwnedHandle,
    name: String,
}

impl Activity {
    pub(crate) fn accept(
        &mut self,
        pid: Option<u32>,
        request: &ClientRequest,
    ) -> Option<RequestEvent> {
        let pid = pid.filter(|&pid| pid != std::process::id())?;
        if !short_text(&request.client, 96) {
            return None;
        }
        self.clients.retain(Client::running);
        if let Some(client) = self.clients.iter_mut().find(|client| client.pid == pid) {
            client.name.clone_from(&request.client);
        } else if self.clients.len() < MAX_RECENT {
            let process = unsafe { OpenProcess(SYNCHRONIZE, 0, pid) };
            if !process.is_null() {
                self.clients.push(Client {
                    pid,
                    process: unsafe { OwnedHandle::from_raw_handle(process) },
                    name: request.client.clone(),
                });
            }
        }
        if request.name == CLIENT_READY {
            return None;
        }
        let correlation = if request.name == SUBMIT_TOOL {
            request
                .arguments
                .get("request_id")
                .and_then(serde_json::Value::as_str)
                .or(request.request_id.as_deref())
        } else {
            request.request_id.as_deref()
        };
        let request_id = correlation
            .filter(|id| short_text(id, 128))
            .map(str::to_owned);
        self.sequence = self.sequence.saturating_add(1);
        Some(RequestEvent {
            sequence: self.sequence,
            at_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as i64,
            client: request.client.clone(),
            request_id,
            tool: if short_text(&request.name, 64) {
                request.name.clone()
            } else {
                String::new()
            },
            outcome: RequestOutcome::Failed,
            review_id: None,
        })
    }

    pub(crate) fn finish(&mut self, event: Option<RequestEvent>, reply: &ToolResult) {
        let review_id = reply
            .as_ref()
            .ok()
            .and_then(|value| value.get("review_id"))
            .and_then(serde_json::Value::as_i64);
        self.latest_review_id = self.latest_review_id.max(review_id.unwrap_or_default());
        let Some(mut event) = event else { return };
        event.review_id = review_id;
        event.outcome = match reply {
            Ok(_) if event.review_id.is_some() => RequestOutcome::ReviewPending,
            Ok(_) => RequestOutcome::Complete,
            Err(problem) if matches!(problem.code.as_str(), "outside_scope" | "unknown_tool") => {
                RequestOutcome::Denied
            }
            Err(_) => RequestOutcome::Failed,
        };
        self.requests.push_front(event);
        self.requests.truncate(MAX_RECENT);
    }

    pub(crate) fn snapshot(&mut self, running: bool) -> ActivitySnapshot {
        self.clients.retain(Client::running);
        ActivitySnapshot {
            running,
            clients: self
                .clients
                .iter()
                .map(|client| client.name.clone())
                .collect(),
            requests: self.requests.iter().cloned().collect(),
            latest_review_id: self.latest_review_id,
        }
    }
}

impl Client {
    fn running(&self) -> bool {
        unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) == WAIT_TIMEOUT }
    }
}
