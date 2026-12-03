use std::cell::RefCell;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use auler_domain::input::{InputDocument, SCHEMA_V1};
use auler_domain::model::{MeetingRef, TermData, TermKey, TermSetup};
use auler_store::{AiHistoryEntry, AiResult, AiWork, ChangeMeta, Origin, StoreError};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;
use serde_json::{Value, json};
use slint::{ComponentHandle, SharedString};

use crate::file_dialog::{FileDialog, choose};
use crate::workspace::Session;
use crate::{AppWindow, Labels};

const MAX_ATTACHMENTS: usize = 3;
const MAX_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
const MAX_PROMPT_BYTES: usize = 16 * 1024;
const MAX_CONTEXT_BYTES: usize = 64 * 1024;
const MAX_CONTEXT_TURNS: usize = 8;

const INSTRUCTIONS: &str = include_str!("conversation-prompt.md");
const MAX_DRAFT_ROWS: usize = 256;

#[derive(Default)]
pub(crate) struct Conversation {
    pub(super) draft: String,
    pub(crate) pending: bool,
    files: Vec<Attachment>,
    problem: Option<Problem>,
}

#[derive(Clone, Copy)]
enum Problem {
    Unsupported,
    Read,
    AttachmentSize,
    PromptSize,
    Reply,
    Draft,
    Context,
    Save,
}

#[derive(Clone)]
struct Attachment {
    name: String,
    bytes: Arc<[u8]>,
    kind: AttachmentKind,
}

#[derive(Clone, Copy)]
enum AttachmentKind {
    Image(&'static str),
    Document(&'static str),
}

impl Attachment {
    fn open(path: &Path, limit: usize) -> Result<Self, Problem> {
        use AttachmentKind::{Document, Image};
        let name = path
            .file_name()
            .ok_or(Problem::Unsupported)?
            .to_string_lossy();
        let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or("");
        let kind = match extension.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" => Image("image/jpeg"),
            "png" => Image("image/png"),
            "webp" => Image("image/webp"),
            "pdf" => Document("application/pdf"),
            "docx" => {
                Document("application/vnd.openxmlformats-officedocument.wordprocessingml.document")
            }
            "pptx" => Document(
                "application/vnd.openxmlformats-officedocument.presentationml.presentation",
            ),
            "xlsx" => Document("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
            "csv" => Document("text/csv"),
            "txt" => Document("text/plain"),
            "md" => Document("text/markdown"),
            "json" => Document("application/json"),
            _ => return Err(Problem::Unsupported),
        };
        let file = File::open(path).map_err(|_| Problem::Read)?;
        let metadata = file.metadata().map_err(|_| Problem::Read)?;
        if !metadata.is_file() || metadata.len() == 0 {
            return Err(Problem::Read);
        }
        if metadata.len() > limit as u64 {
            return Err(Problem::AttachmentSize);
        }
        let mut bytes = Vec::with_capacity(metadata.len() as usize);
        file.take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Problem::Read)?;
        if bytes.len() > limit {
            return Err(Problem::AttachmentSize);
        }
        if bytes.is_empty() {
            return Err(Problem::Read);
        }
        Ok(Self {
            name: name.into_owned(),
            bytes: bytes.into(),
            kind,
        })
    }

    fn input(&self) -> Value {
        let encoded = STANDARD.encode(&self.bytes);
        match self.kind {
            AttachmentKind::Image(mime) => json!({
                "type": "input_image",
                "image_url": format!("data:{mime};base64,{encoded}"),
            }),
            AttachmentKind::Document(mime) => json!({
                "type": "input_file",
                "filename": self.name,
                "file_data": format!("data:{mime};base64,{encoded}"),
            }),
        }
    }
}

pub(super) struct Request {
    term: TermKey,
    revision: u64,
    calendar: Value,
    interface_language: &'static str,
    selected_meeting: Option<Value>,
    id: uuid::Uuid,
    prompt: String,
    files: Vec<Attachment>,
    previous: Vec<(String, String)>,
}

impl Request {
    fn new(
        ui: &AppWindow,
        setup: &TermSetup,
        revision: u64,
        prompt: String,
        files: Vec<Attachment>,
        previous: Vec<(String, String)>,
    ) -> Self {
        let calendar = json!({
            "term": {"year": setup.key.year, "season": setup.key.season.code()},
            "days": setup.days.iter().map(|day| day.code()).collect::<Vec<_>>(),
            "periods": setup.periods.periods(),
            "breaks": setup.periods.breaks(),
            "block_may_cross_break": setup.rules.block_may_cross_break,
            "room_turnaround_minutes": setup.rules.room_turnaround_minutes,
        });
        Self {
            term: setup.key,
            revision,
            calendar,
            interface_language: crate::LANGUAGES
                .get(ui.get_language_index() as usize)
                .copied()
                .unwrap_or("en"),
            selected_meeting: None,
            id: uuid::Uuid::new_v4(),
            prompt,
            files,
            previous,
        }
    }

    pub(super) fn instructions(&self) -> String {
        let prefix = &self.id.to_string()[..8];
        let format = super::INPUT_FORMAT;
        format!(
            "{INSTRUCTIONS}\n\nActive interface language: {}\nActive term calendar: {}\nFictional sample prefix: AI-{prefix}-\n\n{format}",
            self.interface_language, self.calendar
        )
    }

    pub(super) fn input(&self) -> Value {
        let mut messages = Vec::with_capacity(self.previous.len() * 2 + 1);
        for (prompt, reply) in &self.previous {
            messages.push(json!({"role": "user", "content": prompt}));
            messages.push(json!({"role": "assistant", "content": reply}));
        }
        let mut content: Vec<_> = self.files.iter().map(Attachment::input).collect();
        if let Some(meeting) = &self.selected_meeting {
            content.push(json!({"type": "input_text", "text": json!({"selected_meeting": meeting}).to_string()}));
        }
        if !self.prompt.is_empty() {
            content.insert(0, json!({"type": "input_text", "text": self.prompt}));
        }
        messages.push(json!({"role": "user", "content": content}));
        Value::Array(messages)
    }
}

fn selected_meeting(data: &TermData, meeting: MeetingRef) -> Option<Value> {
    let section = data.section(meeting.section)?;
    let course = data.course(section.course)?;
    let placement = data.placements.iter().find(|p| p.meeting == meeting);
    let position = placement.map(|p| json!({
        "day": p.day,
        "start_period": data.setup.periods.get(usize::from(p.start)).map(|period| &period.label),
        "room": p.room.and_then(|id| data.room(id)).map(|room| &room.key),
        "locked": p.locked,
    }));
    Some(
        json!({"course": course.code, "name": course.name, "section": section.code,
        "part": u16::from(meeting.part) + 1, "periods": data.meeting_span(meeting)?, "placement": position}),
    )
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Reply {
    Answer {
        message: String,
    },
    Clarify {
        message: String,
    },
    Draft {
        message: String,
        document: Box<InputDocument>,
    },
}

impl Conversation {
    pub(super) fn edit(&mut self, prompt: String) {
        self.draft = prompt;
        if matches!(self.problem, Some(Problem::PromptSize)) {
            self.problem = None;
        }
    }

    pub(super) fn can_attach(&self) -> bool {
        !self.pending && self.files.len() < MAX_ATTACHMENTS
    }

    pub(super) fn names(&self) -> impl Iterator<Item = &str> {
        self.files.iter().map(|file| file.name.as_str())
    }

    pub(super) fn attach(&mut self, ui: &AppWindow) {
        if !self.can_attach() {
            return;
        }
        let remaining = MAX_ATTACHMENT_BYTES
            - self
                .files
                .iter()
                .map(|file| file.bytes.len())
                .sum::<usize>();
        match choose(ui, FileDialog::OpenAiAttachment) {
            Ok(Some(path)) => self.add_file(&path, remaining),
            Ok(None) => {}
            Err(_) => self.problem = Some(Problem::Read),
        }
    }

    fn add_file(&mut self, path: &Path, remaining: usize) {
        match Attachment::open(path, remaining) {
            Ok(attachment) => {
                self.files.push(attachment);
                self.problem = None;
            }
            Err(problem) => self.problem = Some(problem),
        }
    }

    pub(super) fn remove(&mut self, index: i32) {
        if !self.pending
            && let Ok(index) = usize::try_from(index)
            && index < self.files.len()
        {
            self.files.remove(index);
            self.problem = None;
        }
    }

    pub(super) fn start(
        ui: &AppWindow,
        shared: &Rc<RefCell<Session>>,
        session: &mut Session,
        prompt: &str,
        include_meeting: bool,
    ) {
        let conversation = &mut session.assistant.conversation;
        if conversation.pending
            || session.scope.pending
            || session.ai_task.pending
            || !super::can_submit(&session.chat)
        {
            return;
        }
        conversation.edit(prompt.to_owned());
        let prompt = prompt.trim();
        if prompt.len() > MAX_PROMPT_BYTES {
            conversation.problem = Some(Problem::PromptSize);
            return;
        }
        if prompt.is_empty() && conversation.files.is_empty() {
            return;
        }
        let Some(data) = session.data.as_ref() else {
            return;
        };
        let mut request = Request::new(
            ui,
            &data.setup,
            session.revision,
            prompt.to_owned(),
            conversation.files.clone(),
            previous_messages(&session.assistant.items),
        );
        if include_meeting {
            request.selected_meeting = session
                .workbench
                .selected_meeting()
                .filter(|_| ui.get_page() == 3 && !matches!(ui.get_home_filter(), 4 | 7))
                .and_then(|meeting| selected_meeting(data, meeting));
            if request.selected_meeting.is_none() {
                conversation.problem = Some(Problem::Context);
                return;
            }
        }
        conversation.problem = None;
        conversation.pending = super::submit_scope(
            ui,
            shared,
            &mut session.chat,
            super::ApprovedRequest::Conversation(Box::new(request)),
        );
    }

    pub(super) fn finish(ui: &AppWindow, session: &mut Session, request: Request, reply: String) {
        if !std::mem::take(&mut session.assistant.conversation.pending) {
            return;
        }
        let result = match super::parse_reply::<Reply>(&reply) {
            Ok(Reply::Answer { message } | Reply::Clarify { message })
                if !message.trim().is_empty() =>
            {
                Ok((message, None))
            }
            Ok(Reply::Draft { message, document }) if !message.trim().is_empty() => {
                save_draft(ui, session, &request, *document).map(|id| (message, Some(id)))
            }
            _ => Err(Problem::Reply),
        };
        let (reply, review) = match result {
            Ok(result) => result,
            Err(problem) => {
                session.assistant.conversation.problem = Some(problem);
                return;
            }
        };
        session.assistant.conversation = Self::default();
        super::assistant::record(
            ui,
            session,
            request.term,
            AiWork::Conversation,
            AiResult::Conversation {
                prompt: request.prompt,
                reply,
                attachments: request.files.into_iter().map(|file| file.name).collect(),
                review,
            },
        );
    }

    pub(super) fn message(&self, labels: &Labels) -> SharedString {
        match self.problem {
            Some(Problem::Unsupported) => labels.get_ai_attachment_unsupported(),
            Some(Problem::Read) => labels.get_ai_attachment_read(),
            Some(Problem::AttachmentSize) => labels.get_ai_attachment_size(),
            Some(Problem::PromptSize) => labels.get_ai_prompt_size(),
            Some(Problem::Reply) => labels.get_ai_conversation_reply(),
            Some(Problem::Draft) => labels.get_ai_conversation_draft(),
            Some(Problem::Context) => labels.get_ai_conversation_context(),
            Some(Problem::Save) => labels.get_ai_conversation_save(),
            None => SharedString::default(),
        }
    }
}

fn save_draft(
    ui: &AppWindow,
    session: &mut Session,
    request: &Request,
    document: InputDocument,
) -> Result<i64, Problem> {
    let editable = [
        document.equipment.len(),
        document.rooms.len(),
        document.instructors.len(),
        document.groups.len(),
        document.courses.len(),
        document.sections.len(),
        document.constraints.len(),
        document.placements.len(),
    ]
    .into_iter()
    .sum::<usize>();
    if document.schema != SCHEMA_V1
        || document.term.year != request.term.year
        || document.term.season != request.term.season.code()
        || document.setup.is_some()
        || editable == 0
        || editable + document.unresolved.len() > MAX_DRAFT_ROWS
    {
        return Err(Problem::Draft);
    }
    if session.data.as_ref().map(|data| data.setup.key) != Some(request.term) {
        return Err(Problem::Context);
    }
    let workspace = session.workspace.as_ref().ok_or(Problem::Context)?;
    let meta = ChangeMeta::direct(
        ui.global::<Labels>()
            .get_ai_conversation_title()
            .to_string(),
    )
    .origin(Origin::ChatGpt)
    .actor("ChatGPT")
    .request(request.id.to_string())
    .base(request.revision);
    let draft = workspace
        .create_review(request.term, document, meta)
        .map_err(|error| match error {
            StoreError::StaleRevision { .. } => Problem::Context,
            _ => Problem::Save,
        })?;
    let _ = crate::workspace::refresh_reviews(ui, session);
    Ok(draft.id)
}

fn previous_messages(entries: &[AiHistoryEntry]) -> Vec<(String, String)> {
    let mut remaining = MAX_CONTEXT_BYTES;
    let mut previous = Vec::new();
    for entry in entries {
        let AiResult::Conversation {
            prompt,
            reply,
            attachments,
            ..
        } = &entry.result
        else {
            continue;
        };
        let prompt = if attachments.is_empty() {
            prompt.clone()
        } else {
            format!("{prompt}\n[Attachments: {}]", attachments.join(", "))
        };
        let size = prompt.len() + reply.len();
        if size > remaining || previous.len() == MAX_CONTEXT_TURNS {
            break;
        }
        remaining -= size;
        previous.push((prompt, reply.clone()));
    }
    previous.reverse();
    previous
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AssistantCommand;
    use crate::chatgpt::{self, Activity, ApprovedRequest, Event, Outcome, ScopeOutcome};
    use auler_domain::{input::InputDocument, resolve::resolve};
    use auler_store::{ChangeMeta, Workspace};
    use i_slint_backend_testing::{ElementHandle, TestingBackend, TestingBackendOptions};
    use slint::Model;

    #[test]
    fn conversation_sends_files_and_images_and_stays_with_its_project() {
        let _ = slint::platform::set_platform(Box::new(TestingBackend::new(
            TestingBackendOptions::default(),
        )));
        let ui = AppWindow::new().unwrap();
        crate::init_shell(&ui, 1);
        ui.set_live_workspace(true);
        let shared = Rc::new(RefCell::new(Session::default()));
        chatgpt::assistant::bind(&ui, &shared);
        let dir = tempfile::tempdir().unwrap();
        let project_a = dir.path().join("first.auler");
        let project_b = dir.path().join("second.auler");
        let input =
            InputDocument::from_json(include_str!("../../../samples/reference.json")).unwrap();
        let data = resolve(&input).unwrap();
        let a = Workspace::create(&project_a, "First project").unwrap();
        let b = Workspace::create(&project_b, "Second project").unwrap();
        for workspace in [&a, &b] {
            workspace
                .import_term(data.clone(), ChangeMeta::direct("Sample"))
                .unwrap();
        }
        let mut session = shared.borrow_mut();
        session.chat.loaded = true;
        crate::workspace::activate(&ui, &mut session, a, false).unwrap();
        let revision = session.revision;
        ui.set_assistant_open(true);
        drop(session);
        let composer =
            ElementHandle::find_by_accessible_label(&ui, "Message this workspace’s assistant…")
                .find(|element| element.accessible_value().is_some())
                .unwrap();
        composer.set_accessible_value("Summarize");
        let mut session = shared.borrow_mut();
        assert_eq!(session.assistant.conversation.draft, "Summarize");
        let file = dir.path().join("notes.txt");
        let photo = dir.path().join("photo.JPG");
        std::fs::write(&file, "notes").unwrap();
        std::fs::write(&photo, "photo").unwrap();
        assert!(matches!(
            Attachment::open(&file, 2),
            Err(Problem::AttachmentSize)
        ));
        let conversation = &mut session.assistant.conversation;
        conversation.add_file(&file, MAX_ATTACHMENT_BYTES);
        conversation.add_file(&photo, MAX_ATTACHMENT_BYTES);
        let mut request = Request::new(
            &ui,
            &data.setup,
            revision,
            "Summarize".into(),
            conversation.files.clone(),
            vec![("Prior question".into(), "Prior answer".into())],
        );
        let input = request.input();
        assert_eq!(input[0]["role"], "user");
        assert_eq!(input[1]["content"], "Prior answer");
        assert_eq!(input[2]["content"][0]["text"], "Summarize");
        assert_eq!(input[2]["content"][1]["filename"], "notes.txt");
        assert_eq!(
            input[2]["content"][1]["file_data"],
            "data:text/plain;base64,bm90ZXM="
        );
        assert_eq!(
            input[2]["content"][2]["image_url"],
            "data:image/jpeg;base64,cGhvdG8="
        );
        assert!(!input.to_string().contains("selected_meeting"));
        let placed = &data.placements[0];
        request.selected_meeting = selected_meeting(&data, placed.meeting);
        let content = request.input();
        let included: Value =
            serde_json::from_str(content[2]["content"][3]["text"].as_str().unwrap()).unwrap();
        assert_eq!(
            included["selected_meeting"]["placement"]["room"]["number"],
            data.room(placed.room.unwrap()).unwrap().key.number
        );
        assert!(included["selected_meeting"].get("instructors").is_none());

        conversation.pending = true;
        chatgpt::assistant::render(&ui, &session);
        assert_eq!(composer.accessible_value().unwrap(), "");
        assert_eq!(
            ui.get_assistant_view().messages.row_data(0).unwrap().prompt,
            "Summarize"
        );
        crate::set_shell_language(&ui, 0);
        let failed_request = Request::new(
            &ui,
            &data.setup,
            revision,
            "Summarize".into(),
            Vec::new(),
            Vec::new(),
        );
        crate::set_shell_language(&ui, 1);
        assert!(
            failed_request
                .instructions()
                .contains("Active interface language: ko\n")
        );
        deliver(&ui, &mut session, failed_request, json!({"kind":"invalid"}));
        assert_eq!(composer.accessible_value().unwrap(), "Summarize");
        assert_eq!(ui.get_assistant_view().attachments.row_count(), 2);

        session.assistant.conversation.pending = true;
        chatgpt::assistant::render(&ui, &session);
        let (job, output) = chatgpt::synthetic_job(Activity::Scoped);
        session.chat.job = Some(job);
        output
            .send(completed(
                request,
                json!({"kind": "answer", "message": "First reply"}),
            ))
            .unwrap();
        chatgpt::handle_job_events(&ui, &mut session);
        assert_eq!(composer.accessible_value().unwrap(), "");
        assert!(session.assistant.conversation.draft.is_empty());
        assert_eq!(
            ui.get_assistant_view().messages.row_data(0).unwrap().reply,
            "First reply"
        );
        assert_eq!(ui.get_assistant_view().attachments.row_count(), 0);
        assert!(
            session
                .workspace
                .as_ref()
                .unwrap()
                .ai_history()
                .unwrap()
                .entries
                .is_empty()
        );

        let conversation = &mut session.assistant.conversation;
        conversation.edit("Unsent draft".into());
        conversation.add_file(&file, MAX_ATTACHMENT_BYTES);
        conversation.pending = true;
        let request = Request::new(
            &ui,
            &data.setup,
            revision,
            conversation.draft.clone(),
            conversation.files.clone(),
            Vec::new(),
        );
        let (job, output) = chatgpt::synthetic_job(Activity::Scoped);
        session.chat.job = Some(job);
        crate::workspace::activate(&ui, &mut session, b, false).unwrap();
        output
            .send(completed(
                request,
                json!({"kind": "answer", "message": "Late reply"}),
            ))
            .unwrap();
        chatgpt::handle_job_events(&ui, &mut session);
        drop(session);

        ui.invoke_assistant_action(AssistantCommand::Toggle, 0, "".into());
        assert!(ui.get_assistant_prompt().is_empty());
        assert_eq!(ui.get_assistant_view().messages.row_count(), 0);
        assert_eq!(ui.get_assistant_view().attachments.row_count(), 0);

        let a = Workspace::open(&project_a).unwrap();
        crate::workspace::activate(&ui, &mut shared.borrow_mut(), a, false).unwrap();
        ui.invoke_assistant_action(AssistantCommand::Toggle, 0, "".into());
        assert_eq!(ui.get_assistant_prompt(), "Unsent draft");
        assert_eq!(ui.get_assistant_view().attachments.row_count(), 1);
        assert_eq!(ui.get_assistant_view().messages.row_count(), 1);
        assert!(!ui.get_assistant_view().pending);
    }

    #[test]
    fn timetable_reply_opens_a_review_and_applies_seven_classes_with_notes() {
        let _ = slint::platform::set_platform(Box::new(TestingBackend::new(
            TestingBackendOptions::default(),
        )));
        let ui = AppWindow::new().unwrap();
        crate::init_shell(&ui, 1);
        ui.set_live_workspace(true);
        let shared = Rc::new(RefCell::new(Session::default()));
        chatgpt::assistant::bind(&ui, &shared);
        crate::import::bind(&ui, &shared);
        let dir = tempfile::tempdir().unwrap();
        let workspace =
            Workspace::create(dir.path().join("sample.auler"), "Fictional department").unwrap();
        let input =
            InputDocument::from_json(include_str!("../../../samples/reference.json")).unwrap();
        let setup = resolve(&input).unwrap().setup;
        let term = setup.key;
        workspace
            .create_term(setup.clone(), ChangeMeta::direct("Schedule fixture"))
            .unwrap();
        let mut session = shared.borrow_mut();
        crate::workspace::activate(&ui, &mut session, workspace, false).unwrap();
        ui.set_assistant_open(true);
        let prompt = "학과 시간표 샘플을 만들어주세요. 월요일부터 금요일까지 총 7개의 강의가 있어야 합니다. 3개의 강의는 참고용 메모, 시간표 제약을 추가하세요.";
        session.assistant.conversation.edit(prompt.into());
        let request = Request::new(
            &ui,
            &setup,
            session.revision,
            prompt.into(),
            Vec::new(),
            Vec::new(),
        );
        let instructions = request.instructions();
        assert!(instructions.contains("seven classes Monday to Friday"));
        assert!(instructions.contains("Active interface language: en\n"));
        assert_eq!(request.calendar["term"]["year"], term.year);
        assert_eq!(
            request.calendar["periods"][0]["label"],
            setup.periods.periods()[0].label
        );
        let days = ["mon", "mon", "tue", "wed", "thu", "fri", "fri"];
        let prefix = format!("AI-{}-", &request.id.to_string()[..8]);
        let mut courses = Vec::new();
        let mut sections = Vec::new();
        let mut placements = Vec::new();
        let mut constraints = Vec::new();
        for (index, day) in days.into_iter().enumerate() {
            let code = format!("{prefix}{}", index + 1);
            courses.push(json!({"code": code, "name": format!("Fictional course {}", index + 1)}));
            sections.push(json!({"course": code, "section": "01", "enrollment": 24, "provisional": true, "kind": "lecture", "weekly_periods": 1}));
            placements.push(json!({
                "course": code, "section": "01", "day": day,
                "start_period": setup.periods.periods()[2 * (index % 2)].label,
                "room": {"building": prefix, "number": "101"},
            }));
            if index < 3 {
                constraints.push(json!({
                    "target": {"section": {"course": code, "section": "01"}},
                    "status": "confirmed", "strength": "hard",
                    "rule": {"kind": "avoid_times", "windows": [{"day": day, "first_period": setup.periods.periods()[4].label}]},
                    "note": "Reference memo",
                }));
            }
        }
        let mut response = json!({
            "kind": "draft", "message": "강의 7개의 시간표 초안을 준비했습니다.",
            "document": {
                "schema": SCHEMA_V1, "term": request.calendar["term"],
                "courses": courses, "sections": sections, "placements": placements, "constraints": constraints,
                "rooms": [{"building": prefix, "number": "101", "kind": "lecture", "total_seats": 40}],
            },
        });

        let invalid = Request::new(
            &ui,
            &setup,
            session.revision,
            prompt.into(),
            Vec::new(),
            Vec::new(),
        );
        let original_year = response["document"]["term"]["year"].clone();
        response["document"]["term"]["year"] = json!(term.year + 1);
        deliver(&ui, &mut session, invalid, response.clone());
        assert_eq!(session.assistant.conversation.draft, prompt);
        assert!(
            session
                .workspace
                .as_ref()
                .unwrap()
                .reviews()
                .unwrap()
                .is_empty()
        );

        response["document"]["term"]["year"] = original_year;
        deliver(&ui, &mut session, request, response);
        assert!(
            ui.get_assistant_view()
                .messages
                .row_data(0)
                .unwrap()
                .has_review
        );
        let workspace = session.workspace.as_ref().unwrap();
        assert_eq!(workspace.reviews().unwrap().len(), 1);
        assert!(workspace.load_term(term).unwrap().placements.is_empty());
        drop(session);
        ui.invoke_assistant_action(AssistantCommand::OpenMessageDraft, 0, "".into());
        assert_eq!(ui.get_page(), 8);
        ui.invoke_import_command(9);
        assert_eq!(ui.get_import_view().selected_count, 25);
        ui.invoke_import_command(4);
        let session = shared.borrow();
        let saved = session.workspace.as_ref().unwrap().load_term(term).unwrap();
        assert_eq!(saved.sections.len(), 7);
        assert_eq!(saved.placements.len(), 7);
        assert_eq!(
            saved
                .placements
                .iter()
                .map(|row| row.day)
                .collect::<std::collections::HashSet<_>>()
                .len(),
            5
        );
        assert_eq!(saved.constraints.len(), 3);
        assert!(
            saved
                .constraints
                .iter()
                .all(|condition| condition.is_active()
                    && condition.note.as_deref() == Some("Reference memo"))
        );
    }

    fn deliver(ui: &AppWindow, session: &mut Session, request: Request, reply: Value) {
        session.assistant.conversation.pending = true;
        let (job, output) = chatgpt::synthetic_job(Activity::Scoped);
        session.chat.job = Some(job);
        output.send(completed(request, reply)).unwrap();
        chatgpt::handle_job_events(ui, session);
    }

    fn completed(request: Request, reply: Value) -> Event {
        Event::Finished(Ok(Outcome {
            profile: Default::default(),
            models: Vec::new(),
            welcome: false,
            notice: None,
            tested: false,
            scope: Some(ScopeOutcome::Response(
                ApprovedRequest::Conversation(Box::new(request)),
                reply.to_string(),
            )),
        }))
    }
}
