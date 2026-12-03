use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::Duration;

use auler_domain::input::{InputDocument, SCHEMA_V1};
use auler_domain::model::{SourceRef, TermKey, TermSeason};
use auler_io::xlsx::scope::{
    Area, Cells, CellsError, cell_name, field_name, selected_cells, visible_sheets,
};
use auler_io::xlsx::{OriginalCell, WorksheetPreview};
use auler_store::{AiResult, AiWork, ChangeMeta, Origin, StoreError};
use ring::digest::{Digest, SHA256, digest};
use serde::Serialize;
use serde_json::Value;
use slint::{ComponentHandle, Model as _, ModelRc, SharedString, Timer, TimerMode, VecModel};

use crate::file_dialog::{FileDialog, choose};
use crate::workspace::Session;
use crate::{AppWindow, Labels, ScopeCell, ScopeCommand, ScopeField, ScopeView};

const FILE_LIMIT: u64 = 24 * 1024 * 1024;
const PAYLOAD_LIMIT: usize = 384 * 1024;
const DEFAULT_AREA: &str = "A1:L25";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Context {
    workspace: PathBuf,
    pub(super) term: TermKey,
    pub(super) revision: u64,
}

impl Context {
    pub(super) fn of(session: &Session) -> Option<Self> {
        Some(Self {
            workspace: session.workspace.as_ref()?.path().to_owned(),
            term: session.data.as_ref()?.setup.key,
            revision: session.revision,
        })
    }
}

#[derive(Default)]
pub(crate) struct ScopeState {
    current: Option<Selection>,
    problem: Option<Problem>,
    result: Option<DraftResult>,
    pub(crate) pending: bool,
    cancel_requested: bool,
    local: Option<Receiver<Result<Loaded, Problem>>>,
    timer: Timer,
}

struct Loaded {
    selection: Selection,
    problem: Option<Problem>,
}

struct DraftResult {
    id: i64,
    original: WorksheetPreview,
}

impl Loaded {
    fn inspect(mut selection: Selection) -> Self {
        let problem = selection.refresh().err();
        Self { selection, problem }
    }
}

#[derive(Clone, Copy)]
enum Problem {
    Read,
    Size,
    Range,
    Empty,
    Changed,
    FileChanged,
    TermChanged,
    Response,
    Save,
}

impl Problem {
    fn allows_retry(self) -> bool {
        matches!(self, Self::Changed | Self::Response | Self::Save)
    }
}

struct Source {
    bytes: Vec<u8>,
    path: PathBuf,
    name: String,
    hash: Digest,
    sheets: Vec<String>,
}

impl Source {
    fn open(path: PathBuf) -> Result<Self, Problem> {
        if !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("xlsx"))
        {
            return Err(Problem::Read);
        }
        let bytes = read_bytes(&path)?;
        let sheets = visible_sheets(&bytes).map_err(|_| Problem::Read)?;
        if sheets.is_empty() {
            return Err(Problem::Empty);
        }
        let name = path
            .file_name()
            .unwrap_or(path.as_os_str())
            .to_string_lossy()
            .into_owned();
        Ok(Self {
            hash: digest(&SHA256, &bytes),
            path,
            name,
            bytes,
            sheets,
        })
    }
}

fn read_bytes(path: &Path) -> Result<Vec<u8>, Problem> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .map_err(|_| Problem::Read)?
        .take(FILE_LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Problem::Read)?;
    if bytes.len() as u64 > FILE_LIMIT {
        Err(Problem::Size)
    } else {
        Ok(bytes)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Include,
    Alias,
    Exclude,
}

struct Selection {
    source: Arc<Source>,
    context: Context,
    sheet: usize,
    input_area: String,
    area: Option<Area>,
    cells: Cells,
    modes: BTreeMap<u32, Mode>,
    include_names: bool,
    prompt: String,
}

impl Selection {
    fn new(source: Source, context: Context) -> Self {
        Self {
            source: Arc::new(source),
            context,
            sheet: 0,
            input_area: DEFAULT_AREA.into(),
            area: None,
            cells: Cells::default(),
            modes: BTreeMap::new(),
            include_names: false,
            prompt: String::new(),
        }
    }

    fn refresh(&mut self) -> Result<(), Problem> {
        self.area = None;
        self.cells = Cells::default();
        let area = Area::parse(&self.input_area).ok_or(Problem::Range)?;
        let sheet = self.source.sheets.get(self.sheet).ok_or(Problem::Read)?;
        let cells =
            selected_cells(&self.source.bytes, sheet, area).map_err(|error| match error {
                CellsError::Size => Problem::Size,
                CellsError::Workbook(_) => Problem::Read,
            })?;
        self.area = Some(area);
        self.input_area = area.label();
        self.cells = cells;
        self.modes
            .retain(|column, _| area.columns().contains(column));
        Ok(())
    }

    fn mode(&self, column: u32) -> Mode {
        self.modes.get(&column).copied().unwrap_or(Mode::Include)
    }

    fn payload(&self) -> Result<Preview, Problem> {
        let area = self.area.ok_or(Problem::Range)?;
        if Area::parse(&self.input_area) != Some(area) {
            return Err(Problem::Range);
        }
        self.preview(area)
    }

    fn preview(&self, area: Area) -> Result<Preview, Problem> {
        let local_sheet = &self.source.sheets[self.sheet];
        let safe_file = if self.include_names {
            self.source.name.clone()
        } else {
            "source.xlsx".into()
        };
        let safe_sheet = if self.include_names {
            local_sheet.clone()
        } else {
            "Sheet".into()
        };
        let mut aliases = BTreeMap::new();
        let occupied: BTreeSet<&str> = self
            .cells
            .values
            .values()
            .filter_map(Value::as_str)
            .collect();
        let mut values = BTreeMap::new();
        let mut counter: usize = 0;
        let mut omitted = 0;
        for (&position, value) in &self.cells.values {
            match self.mode(position.1) {
                Mode::Exclude => omitted += 1,
                Mode::Include => {
                    values.insert(cell_name(position), value.clone());
                }
                Mode::Alias => {
                    let token = aliases.entry(value.to_string()).or_insert_with(|| {
                        loop {
                            counter += 1;
                            let candidate = format!("Auler alias {counter}");
                            if !occupied.contains(candidate.as_str()) {
                                break candidate;
                            }
                        }
                    });
                    values.insert(cell_name(position), Value::String(token.clone()));
                }
            }
        }
        if values.is_empty() {
            return Err(Problem::Empty);
        }
        let merges: Vec<_> = self
            .cells
            .merges
            .iter()
            .filter(|(range, _)| range.columns().all(|col| self.mode(col) != Mode::Exclude))
            .map(|(_, label)| label.as_str())
            .collect();
        let shown = self
            .cells
            .values
            .iter()
            .map(|(&pos, original)| {
                let cell = cell_name(pos);
                let value = values.get(&cell).map(Value::to_string);
                ScopeCell {
                    address: cell.into(),
                    original: original.to_string().into(),
                    excluded: value.is_none(),
                    value: value.unwrap_or_default().into(),
                }
            })
            .collect::<Vec<_>>();
        let request = SheetRequest {
            purpose: "convert_workbook",
            term: self.context.term,
            file: &safe_file,
            sheet: &safe_sheet,
            range: area.label(),
            cells: values,
            merges,
            request: (!self.prompt.is_empty()).then_some(self.prompt.as_str()),
        };
        let output = serde_json::to_string_pretty(&request).map_err(|_| Problem::Size)?;
        if output.len() > PAYLOAD_LIMIT {
            return Err(Problem::Size);
        }
        Ok(Preview {
            output,
            omitted,
            skipped: self.cells.skipped,
            omitted_merges: self.cells.partial_merges + self.cells.merges.len()
                - request.merges.len(),
            merge_summary: request.merges.join(", "),
            range: request.range,
            safe_file,
            safe_sheet,
            aliases: aliases
                .into_iter()
                .map(|(value, token)| (token, value))
                .collect(),
            shown,
        })
    }
}

#[derive(Serialize)]
struct SheetRequest<'a> {
    purpose: &'a str,
    term: TermKey,
    file: &'a str,
    sheet: &'a str,
    range: String,
    cells: BTreeMap<String, Value>,
    merges: Vec<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    request: Option<&'a str>,
}

struct Preview {
    output: String,
    omitted: usize,
    skipped: usize,
    omitted_merges: usize,
    safe_file: String,
    safe_sheet: String,
    aliases: BTreeMap<String, String>,
    shown: Vec<ScopeCell>,
    merge_summary: String,
    range: String,
}

/// The only construction path is the scope page's explicit send action.
pub(super) struct SendScope {
    context: Context,
    file: PathBuf,
    hash: Digest,
    preview: Preview,
    original: WorksheetPreview,
}

impl SendScope {
    pub fn text(&self) -> &str {
        &self.preview.output
    }

    pub fn file_unchanged(&self) -> bool {
        read_bytes(&self.file)
            .is_ok_and(|bytes| digest(&SHA256, &bytes).as_ref() == self.hash.as_ref())
    }

    fn document(&self, response: &str) -> Option<InputDocument> {
        const COLLECTIONS: [&str; 7] = [
            "equipment",
            "rooms",
            "groups",
            "instructors",
            "courses",
            "sections",
            "unresolved",
        ];
        let mut value: Value = super::parse_reply(response).ok()?;
        let root = value.as_object_mut()?;
        if root.keys().any(|key| {
            !COLLECTIONS.contains(&key.as_str())
                && !matches!(key.as_str(), "schema" | "term" | "locations")
        }) {
            return None;
        }
        if let Some(locations) = root.get_mut("locations") {
            for source in locations.as_object_mut()?.values_mut() {
                self.localize_source(source)?;
            }
        }
        let mut total = 0usize;
        for collection in COLLECTIONS {
            if let Some(rows) = root.get_mut(collection) {
                let rows = rows.as_array_mut()?;
                total += rows.len();
                if total > 1_000 {
                    return None;
                }
                for row in rows {
                    let fields = row.as_object_mut()?;
                    self.localize_source(fields.get_mut("source")?)?;
                    for (field, value) in fields {
                        if field != "source" {
                            restore_aliases(value, &self.preview.aliases);
                        }
                    }
                }
            }
        }
        let input: InputDocument = serde_json::from_value(value).ok()?;
        (total > 0
            && input.schema == SCHEMA_V1
            && input.term.year == self.context.term.year
            && TermSeason::parse(&input.term.season) == Some(self.context.term.season))
        .then_some(input)
    }

    fn localize_source(&self, value: &mut Value) -> Option<()> {
        let mut source: SourceRef = serde_json::from_value(value.clone()).ok()?;
        if source
            .file
            .as_ref()
            .is_some_and(|file| file != &self.preview.safe_file)
            || source
                .sheet
                .as_ref()
                .is_some_and(|sheet| sheet != &self.preview.safe_sheet)
        {
            return None;
        }
        let row = source.row?;
        if let Some(column) = &mut source.column {
            column.make_ascii_uppercase();
        }
        let has_cell = self.original.original_rows.get(&row)?.iter().any(|cell| {
            source
                .column
                .as_ref()
                .is_none_or(|column| column == &cell.column)
        });
        if !has_cell {
            return None;
        }
        source.file = Some(self.file.file_name()?.to_string_lossy().into_owned());
        source.sheet = Some(self.original.name.clone());
        *value = serde_json::to_value(source).ok()?;
        Some(())
    }
}

fn restore_aliases(value: &mut Value, aliases: &BTreeMap<String, String>) {
    match value {
        Value::String(token) => {
            if let Some(original) = aliases.get(token)
                && let Ok(restored) = serde_json::from_str(original)
            {
                *value = restored;
            }
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| restore_aliases(item, aliases)),
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|item| restore_aliases(item, aliases)),
        _ => {}
    }
}

pub(crate) fn bind(ui: &AppWindow, session: &Rc<RefCell<Session>>) {
    let weak = ui.as_weak();
    let state = session.clone();
    ui.on_scope_action(move |command, value| {
        let Some(ui) = weak.upgrade() else { return };
        let Ok(mut session) = state.try_borrow_mut() else {
            return;
        };
        match command {
            ScopeCommand::StartWorkbook => {
                let prompt = if ui.get_page() == 9 {
                    session
                        .scope
                        .current
                        .as_ref()
                        .map(|selection| selection.prompt.clone())
                        .unwrap_or_default()
                } else {
                    String::new()
                };
                select_file(&ui, &state, &mut session, prompt);
            }
            ScopeCommand::Cancel => {
                if session.scope.pending {
                    super::cancel_request(&mut session.chat);
                    session.scope.cancel_requested = true;
                    super::render(&ui, &session.chat);
                } else {
                    session.scope = ScopeState::default();
                    ui.set_page(8);
                }
            }
            ScopeCommand::Connect => {
                ui.set_ai_resume_page(9);
                super::assistant::open_settings(&ui, &mut session);
            }
            ScopeCommand::Send => send(&ui, &state, &mut session),
            ScopeCommand::OpenDraft => {
                if let Some(result) = session.scope.result.take() {
                    session.scope = ScopeState::default();
                    crate::import::open_chat_draft(
                        &ui,
                        &mut session,
                        result.id,
                        vec![result.original],
                    );
                }
            }
            ScopeCommand::Sheet | ScopeCommand::ApplyRange => {
                inspect(&ui, &state, &mut session.scope, command, value)
            }
            _ => update(&mut session.scope, command, value),
        }
        render(&ui, &session);
    });
    let weak = ui.as_weak();
    let state = session.clone();
    ui.on_scope_range_changed(move |range| {
        let Some(ui) = weak.upgrade() else { return };
        let Ok(mut session) = state.try_borrow_mut() else {
            return;
        };
        if !session.scope.pending
            && session.scope.local.is_none()
            && let Some(current) = &mut session.scope.current
        {
            current.input_area = range.into();
            session.scope.problem = None;
            session.scope.cancel_requested = false;
        }
        render(&ui, &session);
    });
}

pub(super) fn select_file(
    ui: &AppWindow,
    shared: &Rc<RefCell<Session>>,
    session: &mut Session,
    prompt: String,
) {
    if session.scope.pending || session.scope.local.is_some() {
        return;
    }
    match choose(ui, FileDialog::OpenWorkbook) {
        Ok(Some(path)) => load_file(ui, shared, session, path, prompt),
        Ok(None) => {}
        Err(_) => {
            session.scope.problem = Some(Problem::Read);
            ui.set_page(9);
        }
    }
}

pub(crate) fn open_file(
    ui: &AppWindow,
    shared: &Rc<RefCell<Session>>,
    session: &mut Session,
    path: PathBuf,
) {
    let prompt = session
        .scope
        .current
        .as_ref()
        .map(|selection| selection.prompt.clone())
        .unwrap_or_default();
    load_file(ui, shared, session, path, prompt);
}

fn load_file(
    ui: &AppWindow,
    shared: &Rc<RefCell<Session>>,
    session: &mut Session,
    path: PathBuf,
    prompt: String,
) {
    if session.scope.pending || session.scope.local.is_some() {
        return;
    }
    let Some(context) = Context::of(session) else {
        return;
    };
    session.scope = ScopeState::default();
    prepare(ui, shared, &mut session.scope, move || {
        let source = Source::open(path)?;
        let mut selection = Selection::new(source, context);
        selection.prompt = prompt;
        Ok(Loaded::inspect(selection))
    });
    ui.set_page(9);
    ui.set_ai_resume_page(9);
    if !session.chat.loaded {
        super::start(ui, shared, &mut session.chat, super::Command::Load);
        super::render(ui, &session.chat);
    }
}

fn inspect(
    ui: &AppWindow,
    shared: &Rc<RefCell<Session>>,
    scope: &mut ScopeState,
    command: ScopeCommand,
    value: i32,
) {
    if scope.pending || scope.local.is_some() {
        return;
    }
    let Some(current) = scope.current.as_ref() else {
        return;
    };
    let mut selection = Selection {
        source: current.source.clone(),
        context: current.context.clone(),
        sheet: current.sheet,
        input_area: current.input_area.clone(),
        area: None,
        cells: Cells::default(),
        modes: current.modes.clone(),
        include_names: current.include_names,
        prompt: current.prompt.clone(),
    };
    if command == ScopeCommand::Sheet
        && let Ok(index) = usize::try_from(value)
        && index < selection.source.sheets.len()
        && index != selection.sheet
    {
        selection.sheet = index;
        selection.modes.clear();
    }
    scope.problem = None;
    scope.result = None;
    scope.cancel_requested = false;
    prepare(ui, shared, scope, move || Ok(Loaded::inspect(selection)));
}

fn prepare(
    ui: &AppWindow,
    shared: &Rc<RefCell<Session>>,
    scope: &mut ScopeState,
    load: impl FnOnce() -> Result<Loaded, Problem> + Send + 'static,
) {
    let (send, receive) = mpsc::channel();
    if std::thread::Builder::new()
        .name("auler-scope-preview".into())
        .spawn(move || {
            let _ = send.send(load());
        })
        .is_err()
    {
        scope.problem = Some(Problem::Read);
        return;
    }
    scope.local = Some(receive);
    let weak = ui.as_weak();
    let shared = Rc::downgrade(shared);
    scope
        .timer
        .start(TimerMode::Repeated, Duration::from_millis(40), move || {
            let (Some(ui), Some(shared)) = (weak.upgrade(), shared.upgrade()) else {
                return;
            };
            let Ok(mut session) = shared.try_borrow_mut() else {
                return;
            };
            let scope = &mut session.scope;
            let Some(receive) = &scope.local else {
                return;
            };
            match receive.try_recv() {
                Ok(Ok(loaded)) => {
                    scope.current = Some(loaded.selection);
                    scope.problem = loaded.problem;
                }
                Ok(Err(error)) => scope.problem = Some(error),
                Err(TryRecvError::Disconnected) => scope.problem = Some(Problem::Read),
                Err(TryRecvError::Empty) => return,
            }
            scope.local = None;
            scope.timer.stop();
            render(&ui, &session);
        });
}

fn update(scope: &mut ScopeState, command: ScopeCommand, value: i32) {
    if scope.pending || scope.local.is_some() {
        return;
    }
    let Some(selection) = &mut scope.current else {
        return;
    };
    scope.problem = None;
    scope.result = None;
    scope.cancel_requested = false;
    match command {
        ScopeCommand::Names => selection.include_names = value != 0,
        ScopeCommand::IncludeField | ScopeCommand::AliasField => {
            if let Ok(column) = u32::try_from(value)
                && selection
                    .area
                    .is_some_and(|area| area.columns().contains(&column))
            {
                let mode = match (command, selection.mode(column)) {
                    (ScopeCommand::IncludeField, Mode::Exclude)
                    | (ScopeCommand::AliasField, Mode::Alias) => Mode::Include,
                    (ScopeCommand::AliasField, Mode::Include) => Mode::Alias,
                    (ScopeCommand::AliasField, Mode::Exclude) => Mode::Exclude,
                    _ => Mode::Exclude,
                };
                selection.modes.insert(column, mode);
            }
        }
        _ => {}
    }
}

fn send(ui: &AppWindow, shared: &Rc<RefCell<Session>>, session: &mut Session) {
    if session.scope.pending
        || session.scope.local.is_some()
        || session.scope.result.is_some()
        || !session.scope.problem.is_none_or(Problem::allows_retry)
    {
        return;
    }
    let Some(context) = Context::of(session) else {
        return;
    };
    let Some(selection) = &mut session.scope.current else {
        return;
    };
    if context != selection.context {
        selection.context = context;
        session.scope.problem = Some(Problem::Changed);
        return;
    }
    let preview = match selection.payload() {
        Ok(preview) => preview,
        Err(error) => {
            session.scope.problem = Some(error);
            return;
        }
    };
    let scope = SendScope {
        context,
        file: selection.source.path.clone(),
        hash: selection.source.hash,
        original: original_cells(selection),
        preview,
    };
    session.scope.cancel_requested = false;
    session.scope.pending = super::submit_scope(
        ui,
        shared,
        &mut session.chat,
        super::ApprovedRequest::Workbook(Box::new(scope)),
    );
}

fn original_cells(selection: &Selection) -> WorksheetPreview {
    let mut original = WorksheetPreview {
        name: selection.source.sheets[selection.sheet].clone(),
        ..WorksheetPreview::default()
    };
    for (&(row, column), value) in &selection.cells.values {
        if selection.mode(column) == Mode::Exclude {
            continue;
        }
        original.last_row = original.last_row.max(row + 1);
        original.columns = original.columns.max(column + 1);
        original
            .original_rows
            .entry(row + 1)
            .or_default()
            .push(OriginalCell {
                column: field_name(column),
                text: value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_owned),
            });
    }
    original
}

pub(super) fn finish(ui: &AppWindow, session: &mut Session, outcome: super::ScopeOutcome) {
    if !session.scope.pending {
        return;
    }
    session.scope.pending = false;
    session.scope.cancel_requested = false;
    match outcome {
        super::ScopeOutcome::Response(super::ApprovedRequest::Workbook(scope), result)
            if Context::of(session) == Some(scope.context.clone()) =>
        {
            let labels = ui.global::<Labels>();
            let meta = ChangeMeta::direct(labels.get_workbook_ai_review().to_string())
                .origin(Origin::ChatGpt)
                .actor("ChatGPT")
                .request(uuid::Uuid::new_v4().to_string())
                .base(scope.context.revision);
            match (scope.document(&result), &session.workspace) {
                (Some(document), Some(workspace)) => {
                    match workspace.create_review(scope.context.term, document, meta) {
                        Ok(draft) => {
                            session.scope.problem = None;
                            session.scope.result = Some(DraftResult {
                                id: draft.id,
                                original: scope.original,
                            });
                            let _ = crate::workspace::refresh_reviews(ui, session);
                            super::assistant::record(
                                ui,
                                session,
                                scope.context.term,
                                AiWork::Workbook,
                                AiResult::Review(draft.id),
                            );
                        }
                        Err(StoreError::StaleRevision { .. }) => {
                            session.scope.problem = Some(Problem::Changed)
                        }
                        Err(_) => session.scope.problem = Some(Problem::Save),
                    }
                }
                _ => session.scope.problem = Some(Problem::Response),
            }
        }
        super::ScopeOutcome::FileChanged => {
            session.scope.current = None;
            session.scope.problem = Some(Problem::FileChanged);
        }
        super::ScopeOutcome::Response(_, _) => session.scope.problem = Some(Problem::Changed),
    }
    render(ui, session);
}

pub(crate) fn term_changed(session: &mut Session) {
    session.scope = ScopeState {
        problem: Some(Problem::TermChanged),
        ..ScopeState::default()
    };
}

pub(crate) fn render(ui: &AppWindow, session: &Session) {
    let labels = ui.global::<Labels>();
    let chat = &session.chat;
    let activity = super::activity_message(chat, &labels);
    let connected = super::can_submit(chat);
    let mut view = ScopeView {
        connected,
        model_name: chat
            .models
            .get(chat.model)
            .map_or_else(SharedString::default, |model| {
                model.display_name.as_str().into()
            }),
        checking_connection: chat.job.is_some() && !session.scope.pending,
        activity,
        cancelling: session.scope.pending && session.scope.cancel_requested,
        cancelled: connected && !session.scope.pending && session.scope.cancel_requested,
        check_models: chat.profile.status == crate::ChatStatus::Connected && chat.models.is_empty(),
        usage_limited: chat.notice == Some(super::AuthError::Limit),
        pending: session.scope.pending,
        loading: session.scope.local.is_some(),
        active: session.scope.current.is_some(),
        result: session
            .scope
            .result
            .as_ref()
            .map_or_else(SharedString::default, |_| {
                labels.get_workbook_ai_review_saved()
            }),
        ..ScopeView::default()
    };
    let mut problem = session.scope.problem;
    if let Some(selection) = &session.scope.current {
        view.file = selection.source.name.as_str().into();
        let old_sheets = ui.get_scope_view().sheets;
        if old_sheets.iter().map(|name| name.to_string()).eq(selection
            .source
            .sheets
            .iter()
            .cloned())
        {
            view.sheets = old_sheets;
        } else {
            view.sheets = model(
                selection
                    .source
                    .sheets
                    .iter()
                    .map(|name| SharedString::from(name.as_str())),
            );
        }
        view.sheet_index = selection.sheet as i32;
        view.range = selection.input_area.as_str().into();
        view.send_names = selection.include_names;
        view.prompt = selection.prompt.as_str().into();
        let first_values = selection.cells.values.iter().fold(
            BTreeMap::new(),
            |mut first, (&(_, column), value)| {
                first.entry(column).or_insert(value);
                first
            },
        );
        view.fields = model(
            selection
                .area
                .into_iter()
                .flat_map(Area::columns)
                .map(|column| ScopeField {
                    index: column as i32,
                    label: labels.invoke_scope_column(field_name(column).into()),
                    example: first_values
                        .get(&column)
                        .map_or_else(SharedString::default, |value| value.to_string().into()),
                    include: selection.mode(column) != Mode::Exclude,
                    alias: selection.mode(column) == Mode::Alias,
                }),
        );
        view.range_dirty =
            selection.area.is_some() && selection.area != Area::parse(&selection.input_area);
        match selection
            .area
            .ok_or(Problem::Range)
            .and_then(|area| selection.preview(area))
        {
            Ok(preview) => {
                view.can_send = !view.pending
                    && view.connected
                    && !view.loading
                    && !view.range_dirty
                    && view.result.is_empty()
                    && session.scope.problem.is_none_or(Problem::allows_retry);
                view.cells = model(preview.shown);
                view.payload = preview.output.into();
                view.preview_range = labels.invoke_scope_wire_range(preview.range.into());
                if !preview.merge_summary.is_empty() {
                    view.merges = labels.invoke_scope_merges(preview.merge_summary.into());
                }
                view.omitted = labels.invoke_scope_omitted(
                    i32::try_from(preview.omitted).unwrap_or(i32::MAX),
                    i32::try_from(preview.skipped).unwrap_or(i32::MAX),
                    i32::try_from(preview.aliases.len()).unwrap_or(i32::MAX),
                );
                if preview.omitted_merges > 0 {
                    view.omitted_merges = labels.invoke_scope_skipped_merges(
                        i32::try_from(preview.omitted_merges).unwrap_or(i32::MAX),
                    );
                }
                view.summary = labels.invoke_scope_wire_location(
                    preview.safe_file.into(),
                    preview.safe_sheet.into(),
                );
            }
            Err(error) => {
                problem.get_or_insert(error);
            }
        }
    }
    view.notice = match problem {
        Some(Problem::Read) => labels.get_scope_read_error(),
        Some(Problem::Size) => labels.get_scope_size_error(),
        Some(Problem::Range) => labels.get_scope_range_error(),
        Some(Problem::Empty) => labels.get_scope_empty(),
        Some(Problem::Changed) => labels.get_scope_changed(),
        Some(Problem::FileChanged) => labels.get_scope_file_changed(),
        Some(Problem::TermChanged) => labels.get_scope_term_changed(),
        Some(Problem::Response) => labels.get_scope_bad_response(),
        Some(Problem::Save) => labels.get_scope_save_failed(),
        None => SharedString::default(),
    };
    ui.set_scope_view(view);
}

fn model<T: Clone + 'static>(items: impl IntoIterator<Item = T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(items.into_iter().collect::<Vec<_>>()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use auler_domain::input::InputDocument;
    use auler_domain::resolve::resolve;
    use auler_store::{ChangeMeta, Workspace};
    use i_slint_backend_testing::{TestingBackend, TestingBackendOptions};
    use rust_xlsxwriter::{ExcelDateTime, Format, Workbook};
    use slint::LogicalSize;

    #[test]
    fn send_preview_is_the_exact_filtered_payload_and_changes_invalidate_it() {
        let dir = tempfile::tempdir().unwrap();
        let filename = "Private filename.xlsx";
        let path = dir.path().join(filename);
        let mut workbook = Workbook::new();
        let sheet = workbook.add_worksheet();
        sheet.set_name("Private sheet").unwrap();
        sheet.write_string(0, 0, "Section").unwrap();
        sheet
            .write_number_with_format(1, 0, 1, &Format::new().set_num_format("00"))
            .unwrap();
        sheet.write_string(0, 1, "Instructor").unwrap();
        sheet.write_string(1, 1, "Fictional Instructor").unwrap();
        sheet.write_string(1, 2, "exclude@example.invalid").unwrap();
        sheet.write_number(1, 3, 1001).unwrap();
        sheet
            .write_datetime_with_format(
                0,
                3,
                ExcelDateTime::from_ymd(2027, 3, 2).unwrap(),
                &Format::new().set_num_format("yyyy-mm-dd"),
            )
            .unwrap();
        sheet.write_formula(1, 4, "=2+2").unwrap();
        sheet
            .merge_range(0, 4, 0, 5, "Merged example", &Format::new())
            .unwrap();
        sheet.write_string(19, 0, "outside approved range").unwrap();
        workbook
            .add_worksheet()
            .set_name("Hidden sheet")
            .unwrap()
            .set_hidden(true);
        workbook.save(&path).unwrap();

        let workspace =
            Workspace::create(dir.path().join("school.auler"), "Synthetic department").unwrap();
        let input =
            InputDocument::from_json(include_str!("../../../samples/reference.json")).unwrap();
        let data = resolve(&input).unwrap();
        workspace
            .import_term(data, ChangeMeta::direct("Synthetic scope fixture"))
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
        ui.set_page(9);

        let context = Context::of(&session.borrow()).unwrap();
        let source = Source::open(path.clone()).unwrap_or_else(|_| panic!("source did not open"));
        assert_eq!(source.sheets, ["Private sheet"]);
        let mut selection = Selection::new(source, context.clone());
        selection.input_area = "$A$1:E2".into();
        assert!(selection.refresh().is_ok());
        selection.modes.insert(1, Mode::Alias);
        selection.modes.insert(2, Mode::Exclude);
        let preview = selection
            .payload()
            .unwrap_or_else(|_| panic!("payload was not prepared"));
        let wire: Value = serde_json::from_str(&preview.output).unwrap();
        assert_eq!(wire["file"], "source.xlsx");
        assert_eq!(wire["sheet"], "Sheet");
        assert_eq!(wire["range"], "A1:E2");
        assert_eq!(wire["cells"]["A2"], "01");
        assert_eq!(wire["cells"]["B2"], "Auler alias 2");
        assert_eq!(wire["cells"]["D2"], 1001);
        assert_eq!(wire["cells"]["D1"], "2027-03-02");
        assert!(!preview.output.contains("1001.0"));
        for excluded in [
            "Fictional Instructor",
            "exclude@example.invalid",
            "outside approved range",
            "=2+2",
            filename,
        ] {
            assert!(!preview.output.contains(excluded));
        }
        assert_eq!(preview.omitted, 1);
        assert_eq!(preview.skipped, 1);
        assert_eq!(preview.omitted_merges, 1);
        let approved = SendScope {
            context,
            file: path.clone(),
            hash: selection.source.hash,
            original: original_cells(&selection),
            preview,
        };
        assert!(approved.file_unchanged());
        let mut state = session.borrow_mut();
        state.scope.current = Some(selection);
        render(&ui, &state);
        drop(state);
        assert!(ui.get_scope_view().active);
        assert!(!ui.get_scope_view().can_send);
        assert!(
            ui.get_scope_view()
                .cells
                .iter()
                .any(|cell| cell.address == "A2" && cell.value == "\"01\"")
        );
        assert!(ui.get_layout_min_width() <= 1024.0 && ui.get_layout_min_height() <= 640.0);
        capture(&ui, "ko-1024x640-chat-transmission-scope.png");
        let mut state = session.borrow_mut();
        state.chat.profile.status = crate::ChatStatus::Connected;
        state.chat.profile.client_id = Some("example-registered-client".into());
        render(&ui, &state);
        assert!(ui.get_scope_view().check_models);
        assert!(!ui.get_scope_view().can_send);
        state.chat.models.push(
            serde_json::from_value(serde_json::json!({
                "slug": "sample", "display_name": "Sample model", "visibility": "list"
            }))
            .unwrap(),
        );
        render(&ui, &state);
        assert!(ui.get_scope_view().can_send);
        assert_eq!(ui.get_scope_view().payload.as_str(), approved.text());
        assert!(
            ui.get_scope_view()
                .cells
                .iter()
                .any(|cell| cell.excluded && cell.address == "C2")
        );
        drop(state);
        crate::set_shell_language(&ui, 1);
        let term = approved.context.term;
        crate::workspace::refresh(&ui, &mut session.borrow_mut(), Some(term)).unwrap();
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(400));
        capture(&ui, "en-1024x640-chat-transmission-ready.png");
        let (job, sender) = super::super::synthetic_job(super::super::Activity::Scoped);
        {
            let mut state = session.borrow_mut();
            state.chat.job = Some(job);
            state.scope.pending = true;
            super::super::render(&ui, &state.chat);
            render(&ui, &state);
        }
        capture(&ui, "en-1024x640-chat-transmission-waiting.png");
        ui.invoke_scope_action(ScopeCommand::Cancel, 0);
        assert!(ui.get_scope_view().cancelling);
        assert_eq!(ui.get_page(), 9);
        capture(&ui, "en-1024x640-chat-transmission-cancelling.png");
        let outcome = super::super::Outcome {
            profile: super::super::Profile::default(),
            models: Vec::new(),
            welcome: false,
            notice: None,
            tested: false,
            scope: Some(super::super::ScopeOutcome::FileChanged),
        };
        assert!(
            sender
                .send(super::super::Event::Finished(Ok(outcome)))
                .is_ok()
        );
        super::super::handle_job_events(&ui, &mut session.borrow_mut());
        assert!(ui.get_scope_view().cancelled && ui.get_scope_view().can_send);
        assert_eq!(ui.get_scope_view().payload.as_str(), approved.text());
        assert!(ui.get_chat_view().notice.is_empty());
        capture(&ui, "en-1024x640-chat-transmission-cancelled.png");
        ui.invoke_scope_range_changed("A2:A2".into());
        assert!(!ui.get_scope_view().cancelled);
        assert!(ui.get_scope_view().range_dirty);
        assert!(ui.get_scope_view().preview_range.as_str().contains("A1:E2"));
        assert!(!ui.get_scope_view().can_send);
        std::fs::write(path, b"changed").unwrap();
        assert!(!approved.file_unchanged());
        let mut state = session.borrow_mut();
        let approved_selection = state.scope.current.take();
        state.scope.pending = true;
        finish(&ui, &mut state, super::super::ScopeOutcome::FileChanged);
        assert!(!ui.get_scope_view().active);
        assert!(!ui.get_scope_view().notice.is_empty());
        capture(&ui, "en-1024x640-chat-transmission-file-changed.png");
        term_changed(&mut state);
        render(&ui, &state);
        assert!(
            !ui.get_scope_view().active
                && ui
                    .get_scope_view()
                    .notice
                    .as_str()
                    .contains("semester changed")
        );
        let response = serde_json::json!({
            "schema": SCHEMA_V1,
            "term": term,
            "instructors": [{
                "code": "Auler alias 1", "name": "Auler alias 2",
                "source": {"file": "source.xlsx", "sheet": "Sheet", "row": 2, "column": "B"}
            }],
        });
        let mut invalid = response.clone();
        invalid["instructors"][0]["source"]["column"] = serde_json::json!("C");
        assert!(approved.document(&invalid.to_string()).is_none());
        let valid = approved.document(&response.to_string()).unwrap();
        assert_eq!(valid.instructors[0].name, "Fictional Instructor");
        let source = valid.instructors[0].source.as_ref().unwrap();
        assert_eq!(source.file.as_deref(), Some(filename));
        assert_eq!(source.sheet.as_deref(), Some("Private sheet"));
        let before = state.revision;
        state.scope.current = approved_selection.map(|mut selection| {
            selection.input_area = selection.area.unwrap().label();
            selection
        });
        state.scope.pending = true;
        finish(
            &ui,
            &mut state,
            super::super::ScopeOutcome::Response(
                super::super::ApprovedRequest::Workbook(Box::new(approved)),
                response.to_string(),
            ),
        );
        let draft = state.scope.result.as_ref().unwrap();
        let saved = state.workspace.as_ref().unwrap().review(draft.id).unwrap();
        assert_eq!(saved.origin, Origin::ChatGpt);
        assert_eq!(
            state.workspace.as_ref().unwrap().revision().unwrap(),
            before
        );
        assert!(
            draft
                .original
                .original_rows
                .get(&2)
                .unwrap()
                .iter()
                .all(|cell| cell.column != "C")
        );
        crate::set_shell_language(&ui, 0);
        crate::workspace::refresh(&ui, &mut state, Some(term)).unwrap();
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(400));
        capture(&ui, "ko-1024x640-ai-workbook-saved.png");
        drop(state);
        ui.invoke_scope_action(ScopeCommand::OpenDraft, 0);
        assert_eq!(ui.get_page(), 8);
        capture(&ui, "ko-1024x640-ai-workbook-review.png");
        ui.hide().unwrap();
    }

    fn capture(ui: &AppWindow, name: &str) {
        i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(400));
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/tmp/ui-snapshots");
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
