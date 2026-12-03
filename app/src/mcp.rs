use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use auler_mcp::{
    ActivitySnapshot, CatalogKind, ClientRequest, Endpoint, Host, Permissions, RequestOutcome, call,
};
use auler_store::{Origin, ReviewOverview};
use serde_json::json;
use slint::{ComponentHandle, ModelRc, SharedString, Timer, TimerMode, VecModel};

use crate::workspace::{Session, timestamp};
use crate::{
    AppWindow, Labels, McpCategory, McpCommand, McpConnection, McpRequest, McpRequestStatus,
    McpView,
};

#[derive(Default)]
pub(crate) struct McpState {
    permissions: Permissions,
    host: Option<Host>,
    closing: Option<Host>,
    activity: ActivitySnapshot,
    client_kind: i32,
    notice: Option<Notice>,
    test: Option<Receiver<bool>>,
    test_result: Option<bool>,
    review_watermark: Option<i64>,
    inspected_review_id: i64,
    received: BTreeSet<i64>,
    timer: Timer,
}

#[derive(Clone, Copy)]
enum Notice {
    Copied,
    CopyFailed,
    MissingShim,
    StartFailed,
    TestPassed,
    TestFailed,
    ScopeChanged,
}

impl McpState {
    pub(crate) fn scope_changed(&mut self) {
        let was_enabled = self.host.is_some();
        self.disconnect();
        self.closing = None;
        self.timer.stop();
        self.review_watermark = None;
        self.inspected_review_id = 0;
        self.received.clear();
        if was_enabled {
            self.notice = Some(Notice::ScopeChanged);
        }
    }

    fn disconnect(&mut self) {
        if let Some(host) = self.host.take() {
            host.stop();
            self.closing = Some(host);
        }
        self.test = None;
        self.test_result = None;
        self.activity = ActivitySnapshot::default();
        self.notice = None;
    }

    fn poll(&mut self) -> bool {
        let current = self.host.as_ref().map(Host::activity).unwrap_or_default();
        let mut changed = current != self.activity;
        self.activity = current;
        if let Some(test) = &self.test {
            let result = match test.try_recv() {
                Ok(result) => Some(result),
                Err(TryRecvError::Disconnected) => Some(false),
                Err(TryRecvError::Empty) => None,
            };
            if let Some(passed) = result {
                self.test = None;
                self.test_result = Some(passed);
                self.notice = Some(if passed {
                    Notice::TestPassed
                } else {
                    Notice::TestFailed
                });
                changed = true;
            }
        }
        changed
    }

    pub(crate) fn receive_reviews(&mut self, reviews: &[ReviewOverview]) {
        let Some(watermark) = self.review_watermark else {
            return;
        };
        for review in reviews
            .iter()
            .filter(|r| r.origin == Origin::Mcp && r.id > watermark)
        {
            self.received.insert(review.id);
            self.review_watermark = self.review_watermark.max(Some(review.id));
        }
    }

    pub(crate) fn review_opened(&mut self, ui: &AppWindow, id: i64) {
        if self.received.remove(&id) {
            ui.set_mcp_received(self.received_count());
        }
    }

    fn received_count(&self) -> i32 {
        i32::try_from(self.received.len()).unwrap_or(i32::MAX)
    }
}

pub(crate) fn bind(ui: &AppWindow, state: &Rc<RefCell<Session>>) {
    let weak = ui.as_weak();
    let state = state.clone();
    ui.on_mcp_action(move |command, value| {
        let Some(ui) = weak.upgrade() else { return };
        let mut session = state.borrow_mut();
        let can_edit = session.mcp.host.is_none() && session.mcp.closing.is_none();
        match command {
            McpCommand::Enable => enable(&ui, &state, &mut session),
            McpCommand::Disconnect => session.mcp.disconnect(),
            McpCommand::ReviewReceived => {
                if let Some(id) = session.mcp.received.last().copied()
                    && crate::review_screen::select_received(&ui, &mut session, id)
                {
                    session.mcp.received.clear();
                }
            }
            McpCommand::DismissReceived => session.mcp.received.clear(),
            McpCommand::ClientKind => session.mcp.client_kind = value.clamp(0, 1),
            McpCommand::Copy => copy(&mut session.mcp),
            McpCommand::Test => test(&mut session.mcp),
            McpCommand::Catalog if can_edit => {
                if let Some(kind) = usize::try_from(value)
                    .ok()
                    .and_then(|index| CatalogKind::ALL.get(index))
                    .copied()
                    && !session.mcp.permissions.data.remove(&kind)
                {
                    session.mcp.permissions.data.insert(kind);
                }
            }
            McpCommand::Validate if can_edit => session.mcp.permissions.validate = value != 0,
            McpCommand::Submit if can_edit => session.mcp.permissions.submit = value != 0,
            _ => {}
        }
        render(&ui, &session);
    });
}

fn enable(ui: &AppWindow, state: &Rc<RefCell<Session>>, session: &mut Session) {
    if session.mcp.host.is_some() || session.mcp.closing.is_some() {
        return;
    }
    let (Some(workspace), Some(data)) = (&session.workspace, &session.data) else {
        return;
    };
    let Ok(access) = workspace.review_access(data.setup.key) else {
        session.mcp.notice = Some(Notice::StartFailed);
        return;
    };
    let Ok(reviews) = crate::workspace::reviews_for(workspace, data.setup.key) else {
        session.mcp.notice = Some(Notice::StartFailed);
        return;
    };
    let baseline = reviews
        .iter()
        .filter(|review| review.origin == Origin::Mcp)
        .map(|review| review.id)
        .max()
        .unwrap_or_default();
    let Ok(host) = Host::start(access, session.mcp.permissions.clone()) else {
        session.mcp.notice = Some(Notice::StartFailed);
        return;
    };
    session.mcp.activity = host.activity();
    session.mcp.review_watermark.get_or_insert(baseline);
    session.mcp.inspected_review_id = baseline;
    session.mcp.host = Some(host);
    session.mcp.notice = None;

    let weak = ui.as_weak();
    let state = Rc::downgrade(state);
    session
        .mcp
        .timer
        .start(TimerMode::Repeated, Duration::from_millis(350), move || {
            let (Some(ui), Some(state)) = (weak.upgrade(), state.upgrade()) else {
                return;
            };
            let Ok(mut session) = state.try_borrow_mut() else {
                return;
            };
            let mut changed = session.mcp.poll();
            let latest = session.mcp.activity.latest_review_id;
            let closing = session.mcp.closing.as_ref().is_some_and(Host::is_finished);
            if (closing || latest > session.mcp.inspected_review_id)
                && crate::workspace::refresh_reviews(&ui, &mut session).is_ok()
            {
                session.mcp.inspected_review_id = latest;
                if closing {
                    session.mcp.closing = None;
                    session.mcp.timer.stop();
                }
                changed = true;
            }
            if changed {
                render(&ui, &session);
            }
        });
}

fn shim_path() -> Option<PathBuf> {
    let path = std::env::current_exe()
        .ok()?
        .with_file_name("auler-mcp.exe");
    path.is_file().then_some(path)
}

fn configuration(path: &Path, endpoint: &Endpoint, client: i32) -> Option<String> {
    let command = path.to_str()?;
    let args = ["--endpoint", endpoint.id()];
    if client == 1 {
        let command = serde_json::to_string(command).ok()?;
        let args = serde_json::to_string(&args).ok()?;
        Some(format!(
            "[mcp_servers.auler]\ncommand = {command}\nargs = {args}\n"
        ))
    } else {
        serde_json::to_string_pretty(&json!({"mcpServers": {"auler": {
            "type": "stdio", "command": command, "args": args,
        }}}))
        .ok()
    }
}

fn copy(state: &mut McpState) {
    let Some(host) = state.host.as_ref().filter(|_| state.activity.running) else {
        return;
    };
    let Some(settings) =
        shim_path().and_then(|path| configuration(&path, host.endpoint(), state.client_kind))
    else {
        state.notice = Some(Notice::MissingShim);
        return;
    };
    state.notice = Some(
        if arboard::Clipboard::new()
            .and_then(|mut clipboard| clipboard.set_text(settings))
            .is_ok()
        {
            Notice::Copied
        } else {
            Notice::CopyFailed
        },
    );
}

fn test(state: &mut McpState) {
    if state.test.is_some() {
        return;
    }
    let Some(host) = state.host.as_ref().filter(|_| state.activity.running) else {
        return;
    };
    let endpoint = host.endpoint().clone();
    if shim_path().is_none() {
        state.test_result = Some(false);
        state.notice = Some(Notice::MissingShim);
        return;
    }
    probe(state, endpoint);
}

fn probe(state: &mut McpState, endpoint: Endpoint) {
    let (tx, rx) = mpsc::channel();
    match std::thread::Builder::new()
        .name("auler-mcp-test".into())
        .spawn(move || {
            let result = call(
                &endpoint,
                ClientRequest::new("Auler connection test", "auler_get_input_schema", json!({})),
            );
            let _ = tx.send(result.is_ok_and(|value| value["schema_id"] == "auler.input.v1"));
        }) {
        Ok(_) => {
            state.test = Some(rx);
            state.notice = None;
        }
        Err(_) => {
            state.test_result = Some(false);
            state.notice = Some(Notice::TestFailed);
        }
    }
}

pub(crate) fn render(ui: &AppWindow, session: &Session) {
    let labels = ui.global::<Labels>();
    let mcp = &session.mcp;
    ui.set_mcp_received(mcp.received_count());
    let categories = [
        labels.get_mcp_calendar(),
        labels.get_mcp_courses(),
        labels.get_mcp_sections(),
        labels.get_mcp_instructors(),
        labels.get_mcp_groups(),
        labels.get_mcp_rooms(),
        labels.get_mcp_equipment(),
    ];
    let mut catalog = categories
        .into_iter()
        .zip(CatalogKind::ALL)
        .enumerate()
        .map(|(index, (label, kind))| McpCategory {
            index: index as i32,
            label,
            allowed: mcp.permissions.data.contains(&kind),
        })
        .collect::<Vec<_>>();
    let catalog_second = catalog.split_off(4);
    let requests = mcp
        .activity
        .requests
        .iter()
        .map(|entry| McpRequest {
            id: entry.request_id.as_deref().unwrap_or("—").into(),
            tool: match entry.tool.as_str() {
                "auler_get_input_schema" => labels.get_mcp_schema_request(),
                "auler_get_term_data" => labels.get_mcp_catalog_request(),
                "auler_validate_input" => labels.get_mcp_validate_request(),
                "auler_submit_review" => labels.get_mcp_submit_request(),
                _ => labels.get_mcp_unknown_request(),
            },
            status: match entry.outcome {
                RequestOutcome::Complete => McpRequestStatus::Complete,
                RequestOutcome::ReviewPending => McpRequestStatus::ReviewPending,
                RequestOutcome::Denied => McpRequestStatus::Denied,
                RequestOutcome::Failed => McpRequestStatus::Failed,
            },
        })
        .collect::<Vec<_>>();
    let (notice, notice_error) = match mcp.notice {
        None => (SharedString::default(), false),
        Some(Notice::Copied) => (labels.get_mcp_copied(), false),
        Some(Notice::CopyFailed) => (labels.get_mcp_copy_failed(), true),
        Some(Notice::MissingShim) => (labels.get_mcp_missing_shim(), true),
        Some(Notice::StartFailed) => (labels.get_mcp_start_failed(), true),
        Some(Notice::TestPassed) => (labels.get_mcp_test_passed(), false),
        Some(Notice::TestFailed) => (labels.get_mcp_test_failed(), true),
        Some(Notice::ScopeChanged) => (labels.get_mcp_scope_changed(), false),
    };
    let recent = mcp.activity.requests.first();
    ui.set_mcp_view(McpView {
        can_enable: session.workspace.is_some() && session.data.is_some() && mcp.closing.is_none(),
        enabled: mcp.host.is_some(),
        connection: match (
            mcp.host.is_some(),
            mcp.activity.running,
            mcp.activity.clients.is_empty(),
        ) {
            (true, false, _) => McpConnection::Error,
            (true, true, false) => McpConnection::Connected,
            (true, true, true) => McpConnection::Waiting,
            (false, _, _) if matches!(mcp.notice, Some(Notice::StartFailed)) => {
                McpConnection::Error
            }
            _ => McpConnection::Off,
        },
        catalog_first: ModelRc::new(VecModel::from(catalog)),
        catalog_second: ModelRc::new(VecModel::from(catalog_second)),
        validate: mcp.permissions.validate,
        submit: mcp.permissions.submit,
        client_kind: mcp.client_kind,
        client: mcp.activity.clients.join(", ").into(),
        last_time: recent
            .map(|entry| timestamp(entry.at_ms))
            .unwrap_or_default(),
        last_id: recent
            .and_then(|entry| entry.request_id.as_deref())
            .unwrap_or("")
            .into(),
        test_state: if mcp.test.is_some() {
            1
        } else {
            match mcp.test_result {
                Some(true) => 2,
                Some(false) => 3,
                None => 0,
            }
        },
        requests: ModelRc::new(VecModel::from(requests)),
        notice,
        notice_error,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use auler_domain::input::InputDocument;
    use auler_domain::model::TermSeason;
    use auler_domain::resolve::resolve;
    use auler_mcp::RequestEvent;
    use auler_store::{ChangeMeta, Workspace};
    use i_slint_backend_testing::{
        ElementHandle, TestingBackend, TestingBackendOptions, mock_elapsed_time,
    };
    use slint::platform::WindowEvent;
    use slint::{LogicalPosition, LogicalSize, Model};

    #[test]
    fn settings_enable_test_render_and_revoke_on_semester_change() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::create(dir.path().join("sample.auler"), "가상 학과").unwrap();
        let input = InputDocument::from_json(include_str!("../../samples/reference.json")).unwrap();
        let data = resolve(&input).unwrap();
        let key = data.setup.key;
        let other = auler_domain::model::TermKey {
            season: TermSeason::Second,
            ..key
        };
        workspace
            .import_term(data, ChangeMeta::direct("Synthetic MCP data"))
            .unwrap();
        workspace
            .copy_term(key, other, ChangeMeta::direct("Synthetic second semester"))
            .unwrap();

        let _ =
            slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
                mock_time: true,
                threading: false,
                renderer_name: Some("software".into()),
            })));
        let ui = AppWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(1024.0, 640.0));
        ui.show().unwrap();
        crate::init_shell(&ui, 0);
        ui.set_live_workspace(true);
        let session = Rc::new(RefCell::new(Session::default()));
        bind(&ui, &session);
        crate::workspace::activate(&ui, &mut session.borrow_mut(), workspace, false).unwrap();
        crate::workspace::refresh(&ui, &mut session.borrow_mut(), Some(key)).unwrap();
        ui.set_page(6);
        ui.set_settings_tab(2);
        assert!(ui.get_mcp_view().can_enable);
        assert_eq!(ui.get_mcp_view().connection, McpConnection::Off);
        assert!(ui.get_layout_min_width() <= 1024.0 && ui.get_layout_min_height() <= 640.0);
        capture(&ui, "ko-1024x640-mcp-off.png");

        ui.invoke_mcp_action(McpCommand::Catalog, 0);
        ui.invoke_mcp_action(McpCommand::Submit, 1);
        ui.invoke_mcp_action(McpCommand::Enable, 0);
        assert!(ui.get_mcp_view().enabled);
        assert_eq!(ui.get_mcp_view().connection, McpConnection::Waiting);
        ui.invoke_mcp_action(McpCommand::Catalog, 1);
        assert!(!ui.get_mcp_view().catalog_first.row_data(1).unwrap().allowed);
        let endpoint = session
            .borrow()
            .mcp
            .host
            .as_ref()
            .unwrap()
            .endpoint()
            .clone();
        let schema = call(
            &endpoint,
            ClientRequest::new("Local check", "auler_get_input_schema", json!({})),
        )
        .unwrap();
        assert_eq!(schema["term"], json!(key));
        assert_eq!(schema["permissions"]["data"], json!(["calendar"]));
        assert_eq!(schema["permissions"]["submit"], true);

        probe(&mut session.borrow_mut().mcp, endpoint.clone());
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        while ui.get_mcp_view().test_state != 2 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            mock_elapsed_time(Duration::from_millis(400));
        }
        assert_eq!(ui.get_mcp_view().test_state, 2);
        assert!(ui.get_mcp_view().client.is_empty());

        let executable = Path::new(r"C:\Program Files\Auler\auler-mcp.exe");
        let claude: serde_json::Value =
            serde_json::from_str(&configuration(executable, &endpoint, 0).unwrap()).unwrap();
        assert_eq!(
            claude["mcpServers"]["auler"]["command"],
            executable.to_str().unwrap()
        );
        assert_eq!(
            claude["mcpServers"]["auler"]["args"],
            json!(["--endpoint", endpoint.id()])
        );
        let codex = configuration(executable, &endpoint, 1).unwrap();
        assert!(codex.contains(
            "[mcp_servers.auler]\ncommand = \"C:\\\\Program Files\\\\Auler\\\\auler-mcp.exe\""
        ));

        // Capture the layout with synthetic metadata. The bridge test checks the client process lifecycle.
        crate::set_shell_language(&ui, 1);
        crate::workspace::refresh(&ui, &mut session.borrow_mut(), Some(key)).unwrap();
        {
            let mut session = session.borrow_mut();
            session.mcp.activity.clients = vec!["Fictional external client".into()];
            session.mcp.activity.requests = vec![
                RequestEvent {
                    sequence: 2,
                    at_ms: 1800000000000,
                    client: "Fictional external client".into(),
                    request_id: Some("MCP-TEST-009".into()),
                    tool: "auler_submit_review".into(),
                    outcome: RequestOutcome::ReviewPending,
                    review_id: Some(1),
                },
                RequestEvent {
                    sequence: 1,
                    at_ms: 1800000000000,
                    client: "Fictional external client".into(),
                    request_id: Some("MCP-TEST-008".into()),
                    tool: "auler_get_term_data".into(),
                    outcome: RequestOutcome::Denied,
                    review_id: None,
                },
            ];
            render(&ui, &session);
        }
        assert_eq!(ui.get_mcp_view().connection, McpConnection::Connected);
        assert_eq!(ui.get_mcp_view().requests.row_count(), 2);
        capture(&ui, "en-1024x640-mcp-connected.png");
        for (delta, name) in [
            (-1200.0, Some("en-1024x640-mcp-scrolled.png")),
            (1200.0, None),
        ] {
            ui.window().dispatch_event(WindowEvent::PointerScrolled {
                position: LogicalPosition::new(970.0, 550.0),
                delta_x: 0.0,
                delta_y: delta,
            });
            slint::platform::update_timers_and_animations();
            if let Some(name) = name {
                capture(&ui, name);
            }
        }
        ui.window().set_size(LogicalSize::new(1366.0, 768.0));
        capture(&ui, "en-1366x768-mcp-connected.png");
        crate::set_shell_language(&ui, 0);
        crate::workspace::refresh(&ui, &mut session.borrow_mut(), Some(key)).unwrap();
        capture(&ui, "ko-1366x768-mcp-connected.png");

        crate::workspace::refresh(&ui, &mut session.borrow_mut(), Some(other)).unwrap();
        mock_elapsed_time(Duration::from_millis(400));
        assert_eq!(ui.get_mcp_view().connection, McpConnection::Off);
        assert_eq!(ui.get_selected_term_label(), "2027 · 2학기");
        for label in ["학기", "접근할 학기"] {
            let field = ElementHandle::find_by_accessible_label(&ui, label)
                .find(|element| element.accessible_value().is_some())
                .unwrap_or_else(|| panic!("Missing semester selector: {label}"));
            assert_eq!(field.accessible_value().unwrap(), "2027 · 2학기", "{label}");
        }
        assert!(!ui.get_mcp_view().notice.is_empty());
        let denied = call(
            &endpoint,
            ClientRequest::new("Local check", "auler_get_input_schema", json!({})),
        )
        .unwrap_err();
        assert_eq!(denied.code, "connection_unavailable");
        capture(&ui, "ko-1366x768-mcp-scope-changed.png");
        ui.hide().unwrap();
    }

    #[test]
    fn received_drafts_are_grouped_and_open_the_shared_review_workflow() {
        let dir = tempfile::tempdir().unwrap();
        let workspace = Workspace::create(dir.path().join("review.auler"), "가상 학과").unwrap();
        let input = InputDocument::from_json(include_str!("../../samples/reference.json")).unwrap();
        let data = resolve(&input).unwrap();
        let key = data.setup.key;
        workspace
            .import_term(data, ChangeMeta::direct("Synthetic MCP data"))
            .unwrap();
        let revision = workspace.revision().unwrap();

        let _ =
            slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
                mock_time: true,
                threading: false,
                renderer_name: Some("software".into()),
            })));
        let ui = AppWindow::new().unwrap();
        ui.window().set_size(LogicalSize::new(1024.0, 640.0));
        ui.show().unwrap();
        crate::init_shell(&ui, 0);
        let session = Rc::new(RefCell::new(Session::default()));
        bind(&ui, &session);
        crate::import::bind(&ui, &session);
        crate::review_screen::bind(&ui, &session);
        crate::workspace::activate(&ui, &mut session.borrow_mut(), workspace, false).unwrap();
        ui.set_live_workspace(true);
        ui.invoke_mcp_action(McpCommand::Submit, 1);
        ui.invoke_mcp_action(McpCommand::Enable, 0);
        let endpoint = session
            .borrow()
            .mcp
            .host
            .as_ref()
            .unwrap()
            .endpoint()
            .clone();
        let submit = |number: u32, revision: u64| {
            let draft = call(&endpoint, ClientRequest::new(
                "Example Claude Code", "auler_submit_review", json!({
                    "document": { "schema": "auler.input.v1", "term": key, "courses": [{
                        "code": format!("MCP{number}"), "name": format!("가상 과목 {number}"),
                        "source": {"file": "가상 원본.xlsx", "sheet": "개설과목", "row": 9, "column": "B"}
                    }] },
                    "request_id": format!("example-{number}"), "reference_revision": revision,
                    "summary": format!("가상 엑셀 변환 요청 {number}")
                }),
            )).unwrap();
            draft["review_id"].as_i64().unwrap()
        };
        let first = submit(1, revision);
        mock_elapsed_time(Duration::from_millis(400));
        assert_eq!(ui.get_mcp_received(), 1);
        assert_eq!(ui.get_page(), 0);
        capture(&ui, "ko-1024x640-mcp-received-one.png");

        assert_eq!(submit(1, revision), first);
        let second = submit(2, revision);
        assert_eq!(submit(2, revision), second);
        mock_elapsed_time(Duration::from_millis(400));
        assert_eq!(ui.get_mcp_received(), 2);
        assert_eq!(ui.get_review_count(), 2);
        assert_eq!(
            session
                .borrow()
                .workspace
                .as_ref()
                .unwrap()
                .revision()
                .unwrap(),
            revision
        );
        assert!(ui.get_layout_min_width() <= 1024.0 && ui.get_layout_min_height() <= 640.0);
        capture(&ui, "ko-1024x640-mcp-received-two.png");
        crate::set_shell_language(&ui, 1);
        crate::workspace::refresh(&ui, &mut session.borrow_mut(), Some(key)).unwrap();
        ui.window().set_size(LogicalSize::new(1366.0, 768.0));
        capture(&ui, "en-1366x768-mcp-received-two.png");
        crate::set_shell_language(&ui, 0);
        crate::workspace::refresh(&ui, &mut session.borrow_mut(), Some(key)).unwrap();
        ui.window().set_size(LogicalSize::new(1024.0, 640.0));

        ui.invoke_review_queue_action(0, 4); // The notification can be opened from any filter.
        ui.invoke_mcp_action(McpCommand::ReviewReceived, 0);
        assert_eq!(ui.get_mcp_received(), 0);
        assert_eq!(ui.get_page(), 4);
        let review = ui.get_review_queue();
        assert!(review.selected);
        assert_eq!(review.active, 0);
        assert_eq!(review.detail.origin, "MCP");
        assert_eq!(review.request, "example-2");
        assert_eq!(review.session_name, "Example Claude Code");
        capture(&ui, "ko-1024x640-mcp-review-selected.png");
        ui.invoke_open_review(review.detail.index);
        assert_eq!(ui.get_page(), 8);
        let import = ui.get_import_view();
        assert_eq!(import.current_source, "가상 원본.xlsx · 개설과목 · B9");
        assert_eq!(import.reference_version, review.detail.base);
        assert!(!import.can_apply);
        assert!(
            import
                .converted
                .iter()
                .any(|line| line.contains("가상 과목 2"))
        );
        capture(&ui, "ko-1024x640-mcp-source-and-converted.png");

        ui.invoke_import_check(0, true);
        assert!(ui.get_import_view().can_apply);
        ui.invoke_import_command(4);
        let session_ref = session.borrow();
        let store = session_ref.workspace.as_ref().unwrap();
        assert!(
            store
                .load_term(key)
                .unwrap()
                .courses
                .iter()
                .any(|course| course.code.as_str() == "MCP2")
        );
        assert!(store.finalized(key).unwrap().is_empty());
        assert_eq!(store.reviews().unwrap().len(), 2);
        let revision = store.revision().unwrap();
        let first_index = session_ref
            .review_ids
            .iter()
            .position(|&id| id == first)
            .unwrap() as i32;
        drop(session_ref);
        ui.invoke_open_review(first_index);
        assert!(ui.get_import_view().can_refresh);
        assert!(!ui.get_import_view().can_apply);
        assert!(!ui.get_import_view().can_replace);
        capture(&ui, "ko-1024x640-mcp-review-stale.png");

        let third = submit(3, revision);
        assert_eq!(ui.get_mcp_received(), 0);
        ui.invoke_mcp_action(McpCommand::Disconnect, 0);
        assert_eq!(ui.get_mcp_view().connection, McpConnection::Off);
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !ui.get_mcp_view().can_enable && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
            mock_elapsed_time(Duration::from_millis(400));
        }
        assert!(ui.get_mcp_view().can_enable);
        assert_eq!(ui.get_mcp_received(), 1);
        let third_index = session
            .borrow()
            .review_ids
            .iter()
            .position(|&id| id == third)
            .unwrap() as i32;
        ui.invoke_open_review(third_index);
        assert_eq!(ui.get_mcp_received(), 0);
        ui.hide().unwrap();
    }

    fn capture(ui: &AppWindow, name: &str) {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .join("target/tmp/ui-snapshots");
        std::fs::create_dir_all(&dir).unwrap();
        let shot = ui.window().take_snapshot().unwrap();
        let mut encoder = png::Encoder::new(
            std::fs::File::create(dir.join(name)).unwrap(),
            shot.width(),
            shot.height(),
        );
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(shot.as_bytes())
            .unwrap();
    }
}
