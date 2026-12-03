use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::SystemTime;

use auler_domain::model::TermKey;
use auler_store::{AI_HISTORY_LIMIT, AiHistoryEntry, AiResult, AiWork};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};

use crate::workspace::Session;
use crate::{AiHistoryCard, AiTaskKind, AppWindow, AssistantCommand, AssistantView, Labels};

use super::conversation::Conversation;

pub(crate) type ProjectKey = (PathBuf, Option<SystemTime>);

#[derive(Default)]
pub(crate) struct AssistantState {
    loaded: bool,
    retain: bool,
    pub(super) items: Vec<AiHistoryEntry>,
    error: bool,
    prompt_too_long: bool,
    pub(crate) conversation: Conversation,
}

pub(crate) fn activate(ui: &AppWindow, session: &mut Session, workspace: &auler_store::Workspace) {
    let path = workspace.path();
    let canonical = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    let created = path.metadata().and_then(|metadata| metadata.created()).ok();
    let project = (canonical, created);
    if let Some(previous) = session.assistant_project.replace(project.clone())
        && session.workspace.is_some()
    {
        session.assistant.conversation.pending = false;
        session
            .assistants
            .insert(previous, std::mem::take(&mut session.assistant));
    }
    session.assistant = session.assistants.remove(&project).unwrap_or_default();
    ui.set_assistant_prompt(session.assistant.conversation.draft.as_str().into());
    ui.set_assistant_view(AssistantView::default());
    ui.set_assistant_template(-1);
    ui.set_assistant_open(false);
}

pub(crate) fn bind(ui: &AppWindow, shared: &Rc<RefCell<Session>>) {
    let (weak, state) = (ui.as_weak(), shared.clone());
    ui.on_assistant_action(move |command, index, prompt| {
        let Some(ui) = weak.upgrade() else { return };
        let Ok(mut session) = state.try_borrow_mut() else {
            return;
        };
        match command {
            AssistantCommand::Load => load(&mut session),
            AssistantCommand::Toggle if ui.get_assistant_open() => ui.set_assistant_open(false),
            AssistantCommand::Toggle => {
                if session.data.is_none() {
                    return;
                }
                session.assistant.prompt_too_long = false;
                load(&mut session);
                ui.set_assistant_open(true);
                if !session.chat.loaded {
                    super::start(&ui, &state, &mut session.chat, super::Command::Models);
                    super::render(&ui, &session.chat);
                }
            }
            AssistantCommand::Close => ui.set_assistant_open(false),
            AssistantCommand::Edit => {
                session.assistant.prompt_too_long = false;
                let conversation = &mut session.assistant.conversation;
                if conversation.pending {
                    return;
                }
                let had_message = !conversation.message(&ui.global::<Labels>()).is_empty()
                    || ui.get_assistant_view().prompt_too_long;
                conversation.edit(prompt.into());
                if !had_message {
                    return;
                }
            }
            AssistantCommand::Attach => session.assistant.conversation.attach(&ui),
            AssistantCommand::Remove => session.assistant.conversation.remove(index),
            AssistantCommand::Send => {
                load(&mut session);
                Conversation::start(&ui, &state, &mut session, &prompt, index == 1);
            }
            AssistantCommand::Cancel => {
                if session.assistant.conversation.pending {
                    super::cancel_request(&mut session.chat);
                    super::render(&ui, &session.chat);
                }
            }
            AssistantCommand::Settings => {
                open_settings(&ui, &mut session);
            }
            AssistantCommand::Retain if !session.assistant.conversation.pending => {
                let retain = index != 0;
                if let Some(workspace) = &session.workspace {
                    let saved = if retain {
                        session.assistant.items.clone()
                    } else {
                        Vec::new()
                    };
                    match workspace.set_ai_history_retention(retain, saved) {
                        Ok(()) => {
                            session.assistant.retain = retain;
                            session.assistant.error = false;
                            if !retain {
                                session.assistant.items.clear();
                            }
                        }
                        Err(_) => session.assistant.error = true,
                    }
                }
            }
            AssistantCommand::Retain => {}
            AssistantCommand::Launch => {
                if prompt.len() > 4096 {
                    session.assistant.prompt_too_long = true;
                    render(&ui, &session);
                    return;
                }
                if session.ai_task.pending
                    || session.scope.pending
                    || session.assistant.conversation.pending
                {
                    return;
                }
                session.assistant.prompt_too_long = false;
                let work = match index {
                    0 => AiWork::Workbook,
                    1 => AiWork::Memo,
                    2 => AiWork::Explain,
                    3 => AiWork::Alternatives,
                    4 => AiWork::Notice,
                    5 => AiWork::Handover,
                    _ => return,
                };
                ui.set_assistant_open(false);
                ui.set_assistant_template(-1);
                if work == AiWork::Workbook {
                    super::scope::select_file(&ui, &state, &mut session, prompt.into());
                    super::scope::render(&ui, &session);
                } else if let Some(kind) = kind(work) {
                    super::tasks::start(&ui, &state, &mut session, kind, prompt.into());
                }
            }
            AssistantCommand::Open => {
                if session.ai_task.pending
                    || session.scope.pending
                    || session.assistant.conversation.pending
                {
                    return;
                }
                let term = session.data.as_ref().map(|data| data.setup.key);
                if let Some(entry) = usize::try_from(index)
                    .ok()
                    .and_then(|index| {
                        session
                            .assistant
                            .items
                            .iter()
                            .filter(|entry| {
                                Some(entry.term) == term && entry.work != AiWork::Conversation
                            })
                            .nth(index)
                    })
                    .cloned()
                {
                    ui.set_assistant_open(false);
                    match entry.result {
                        AiResult::Review(id) => {
                            if session
                                .workspace
                                .as_ref()
                                .and_then(|workspace| workspace.review(id).ok())
                                .is_some_and(|draft| draft.term == entry.term)
                            {
                                crate::import::open_chat_draft(&ui, &mut session, id, Vec::new());
                            }
                        }
                        AiResult::Text {
                            content,
                            source,
                            citations,
                        } => {
                            if let Some(kind) = kind(entry.work) {
                                super::tasks::open_history(
                                    &ui,
                                    &mut session,
                                    kind,
                                    content,
                                    source,
                                    citations,
                                );
                            }
                        }
                        AiResult::Conversation { .. } => {}
                    }
                }
            }
            AssistantCommand::OpenMessageDraft => {
                if session.ai_task.pending
                    || session.scope.pending
                    || session.assistant.conversation.pending
                {
                    return;
                }
                let Some(term) = session.data.as_ref().map(|data| data.setup.key) else {
                    return;
                };
                if let Some(id) = usize::try_from(index).ok().and_then(|index| {
                    let entry = conversations(&session.assistant).nth(index)?;
                    match entry.result {
                        AiResult::Conversation {
                            review: Some(id), ..
                        } if entry.term == term => Some(id),
                        _ => None,
                    }
                }) {
                    ui.set_assistant_open(false);
                    crate::import::open_chat_draft(&ui, &mut session, id, Vec::new());
                }
            }
        }
        render(&ui, &session);
    });
}

fn conversations(state: &AssistantState) -> impl Iterator<Item = &AiHistoryEntry> {
    state
        .items
        .iter()
        .rev()
        .filter(|entry| matches!(entry.result, AiResult::Conversation { .. }))
}

pub(super) fn open_settings(ui: &AppWindow, session: &mut Session) {
    load(session);
    ui.set_assistant_open(false);
    ui.set_settings_tab(1);
    ui.set_page(6);
    render(ui, session);
}

fn load(session: &mut Session) {
    if session.assistant.loaded {
        return;
    }
    let Some(workspace) = &session.workspace else {
        return;
    };
    match workspace.ai_history() {
        Ok(history) => {
            session.assistant.loaded = true;
            session.assistant.retain = history.retain;
            session.assistant.error = false;
            let items = &mut session.assistant.items;
            for entry in history.entries {
                if !items.contains(&entry) {
                    items.push(entry);
                }
            }
            items.sort_by_key(|item| std::cmp::Reverse(item.at_ms));
            items.truncate(AI_HISTORY_LIMIT);
        }
        Err(_) => session.assistant.error = true,
    }
}

pub(super) fn record(
    ui: &AppWindow,
    session: &mut Session,
    term: TermKey,
    work: AiWork,
    result: AiResult,
) {
    let entry = AiHistoryEntry {
        term,
        work,
        result,
        at_ms: chrono::Utc::now().timestamp_millis(),
    };
    if let Some(workspace) = &session.workspace {
        session.assistant.error = workspace.record_ai_result(entry.clone()).is_err();
    }
    session.assistant.items.insert(0, entry);
    session.assistant.items.truncate(AI_HISTORY_LIMIT);
    render(ui, session);
}

pub(super) fn work(kind: AiTaskKind) -> AiWork {
    match kind {
        AiTaskKind::Memo => AiWork::Memo,
        AiTaskKind::Explain => AiWork::Explain,
        AiTaskKind::Alternatives => AiWork::Alternatives,
        AiTaskKind::Notice => AiWork::Notice,
        AiTaskKind::Handover => AiWork::Handover,
    }
}

fn kind(work: AiWork) -> Option<AiTaskKind> {
    match work {
        AiWork::Workbook | AiWork::Conversation => None,
        AiWork::Memo => Some(AiTaskKind::Memo),
        AiWork::Explain => Some(AiTaskKind::Explain),
        AiWork::Alternatives => Some(AiTaskKind::Alternatives),
        AiWork::Notice => Some(AiTaskKind::Notice),
        AiWork::Handover => Some(AiTaskKind::Handover),
    }
}

pub(crate) fn render(ui: &AppWindow, session: &Session) {
    let conversation = &session.assistant.conversation;
    let prompt = if conversation.pending {
        ""
    } else {
        conversation.draft.as_str()
    };
    if ui.get_assistant_prompt().as_str() != prompt {
        ui.set_assistant_prompt(prompt.into());
    }
    if !ui.get_assistant_open() && !(ui.get_page() == 6 && ui.get_settings_tab() == 1) {
        return;
    }
    let labels = ui.global::<Labels>();
    let term = session.data.as_ref().map(|data| data.setup.key);
    let cards = session
        .assistant
        .items
        .iter()
        .filter(|entry| Some(entry.term) == term)
        .filter_map(|entry| {
            let title = kind(entry.work).map_or_else(
                || labels.get_workbook_ai_review(),
                |kind| super::tasks::title(&labels, kind),
            );
            let (details, source, review) = match &entry.result {
                AiResult::Review(id) => (
                    labels.get_ai_panel_review_result(),
                    labels.invoke_ai_panel_draft_id(id.to_string().into()),
                    true,
                ),
                AiResult::Text {
                    content,
                    source,
                    citations,
                } => {
                    let snippet: SharedString = content
                        .lines()
                        .find(|line| !line.trim().is_empty())
                        .unwrap_or("")
                        .chars()
                        .take(130)
                        .collect::<String>()
                        .into();
                    let facts = if citations.is_empty() {
                        source.as_str().into()
                    } else {
                        labels
                            .invoke_ai_panel_sources(source.as_str().into(), citations.len() as i32)
                    };
                    (snippet, facts, false)
                }
                AiResult::Conversation { .. } => return None,
            };
            Some(AiHistoryCard {
                title,
                details,
                time: crate::workspace::timestamp(entry.at_ms),
                source,
                review,
            })
        })
        .collect::<Vec<_>>();
    let mut messages = conversations(&session.assistant)
        .filter_map(|entry| {
            let AiResult::Conversation {
                prompt,
                reply,
                attachments,
                review,
            } = &entry.result
            else {
                return None;
            };
            Some(crate::AiMessage {
                prompt: prompt.as_str().into(),
                reply: reply.as_str().into(),
                attachments: attachments.join("  ·  ").into(),
                has_review: review.is_some(),
                current_term: Some(entry.term) == term,
            })
        })
        .collect::<Vec<_>>();
    if conversation.pending {
        messages.push(crate::AiMessage {
            prompt: conversation.draft.trim().into(),
            reply: SharedString::default(),
            attachments: conversation
                .names()
                .collect::<Vec<_>>()
                .join("  ·  ")
                .into(),
            ..Default::default()
        });
    }
    ui.set_assistant_view(AssistantView {
        retain: session.assistant.retain,
        retention_ready: session.assistant.loaded,
        error: session.assistant.error,
        prompt_too_long: session.assistant.prompt_too_long,
        cards: ModelRc::new(VecModel::from(cards)),
        messages: ModelRc::new(VecModel::from(messages)),
        attachments: ModelRc::new(VecModel::from(
            conversation
                .names()
                .map(SharedString::from)
                .collect::<Vec<_>>(),
        )),
        can_attach: conversation.can_attach(),
        pending: conversation.pending,
        composer_error: conversation.message(&labels),
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use auler_domain::{input::InputDocument, resolve::resolve};
    use auler_store::{ChangeMeta, Origin, Workspace};
    use i_slint_backend_testing::{
        ElementHandle, TestingBackend, TestingBackendOptions, mock_elapsed_time,
    };
    use slint::{LogicalSize, Model as _};
    use std::time::Duration;

    #[test]
    fn assistant_opens_lazily_and_retains_results_only_after_opt_in() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("assistant.auler");
        let workspace = Workspace::create(&path, "Synthetic department").unwrap();
        let input =
            InputDocument::from_json(include_str!("../../../samples/reference.json")).unwrap();
        let term = input.term.year;
        let data = resolve(&input).unwrap();
        let key = data.setup.key;
        workspace
            .import_term(data, ChangeMeta::direct("Synthetic assistant data"))
            .unwrap();
        let draft = workspace
            .create_review(
                key,
                InputDocument::new(term, key.season.code()),
                ChangeMeta::direct("Synthetic draft").origin(Origin::ChatGpt),
            )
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
        let state = Rc::new(RefCell::new(Session::default()));
        bind(&ui, &state);
        super::super::tasks::bind(&ui, &state);
        crate::workbench::bind(&ui, &state);
        crate::workspace::activate(&ui, &mut state.borrow_mut(), workspace, false).unwrap();
        {
            let mut session = state.borrow_mut();
            session.chat.loaded = true;
            session.chat.profile.status = crate::ChatStatus::Connected;
            super::super::render(&ui, &session.chat);
            assert!(!session.assistant.loaded && !ui.get_assistant_open());
            record(
                &ui,
                &mut session,
                key,
                AiWork::Workbook,
                AiResult::Review(draft.id),
            );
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
            assert!(!session.assistant.loaded);
        }
        ui.set_page(3);
        ui.invoke_work_action(1, 0);
        ElementHandle::find_by_accessible_label(&ui, "AI 도우미")
            .next()
            .unwrap()
            .invoke_accessible_default_action();
        assert!(ui.get_assistant_open() && state.borrow().assistant.loaded);
        assert_eq!(ui.get_assistant_view().cards.row_count(), 1);
        capture(&ui, "ko-1024x640-assistant-templates.png");
        let choice_label = format!("선택 수업 포함 · {}", ui.get_workbench_view().title);
        let choice = ElementHandle::find_by_accessible_label(&ui, choice_label.as_str())
            .next()
            .unwrap();
        assert_eq!(choice.accessible_checked(), Some(false));
        choice.invoke_accessible_default_action();
        assert_eq!(choice.accessible_checked(), Some(true));
        ElementHandle::find_by_accessible_label(&ui, "다른 시간·강의실 추천")
            .next()
            .unwrap()
            .invoke_accessible_default_action();
        assert!(
            ElementHandle::find_by_accessible_label(&ui, "보내기")
                .next()
                .is_none()
        );
        assert!(
            ElementHandle::find_by_accessible_label(&ui, "보낼 자료 확인")
                .next()
                .is_some()
        );
        capture(&ui, "ko-1024x640-assistant-selected-meeting.png");
        ElementHandle::find_by_accessible_label(&ui, "일반 대화로 전환")
            .next()
            .unwrap()
            .invoke_accessible_default_action();
        assert!(
            ElementHandle::find_by_accessible_label(&ui, "설정").any(|element| {
                let position = element.absolute_position();
                position.x > 800.0 && position.y < 130.0
            })
        );
        ElementHandle::find_by_accessible_label(&ui, "첨부 자료 요약")
            .next()
            .unwrap()
            .invoke_accessible_default_action();
        assert!(
            ui.get_assistant_prompt()
                .starts_with("첨부 자료를 요약하고")
        );
        assert_eq!(
            ElementHandle::find_by_accessible_label(
                &ui,
                "시간표·기초자료에 대해 무엇이든 물어보세요…"
            )
            .find_map(|element| element.accessible_value())
            .unwrap(),
            ui.get_assistant_prompt()
        );
        assert_eq!(
            state.borrow().assistant.conversation.draft,
            ui.get_assistant_prompt().as_str()
        );
        capture(&ui, "ko-1024x640-assistant-scope.png");
        assert!(ui.get_layout_min_width() <= 1024.0 && ui.get_layout_min_height() <= 640.0);
        ui.window().set_size(LogicalSize::new(1440.0, 900.0));
        capture(&ui, "ko-1440x900-assistant-docked.png");
        ui.window().set_size(LogicalSize::new(1024.0, 640.0));

        ui.invoke_assistant_action(AssistantCommand::Retain, 1, "".into());
        assert!(
            state
                .borrow()
                .workspace
                .as_ref()
                .unwrap()
                .ai_history()
                .unwrap()
                .retain
        );
        let prompt = "목요일 1교시 수업이 어렵습니다.";
        ui.invoke_assistant_action(AssistantCommand::Launch, 1, prompt.into());
        assert!(!ui.get_assistant_open());
        assert_eq!(ui.get_page(), 10);
        assert_eq!(ui.get_ai_task_view().memo.as_str(), prompt);
        ui.invoke_ai_task_action(crate::AiTaskCommand::Target, 0);
        assert!(ui.get_ai_task_view().payload.as_str().contains(prompt));
        assert!(!state.borrow().ai_task.pending && state.borrow().chat.job.is_none());
        record(
            &ui,
            &mut state.borrow_mut(),
            key,
            AiWork::Notice,
            AiResult::Text {
                content: "Review Monday's timetable [1].".into(),
                source: "Final version 1 · All sections".into(),
                citations: vec!["[1] Monday timetable".into()],
            },
        );
        record(
            &ui,
            &mut state.borrow_mut(),
            key,
            AiWork::Conversation,
            AiResult::Conversation {
                prompt: "Summarize the timetable requests.".into(),
                reply: "The department asked to leave Thursday morning free. Check which meetings conflict with that request.".into(),
                attachments: vec!["scheduling-notes.txt".into()],
                review: None,
            },
        );

        drop(state.borrow_mut().workspace.take());
        let workspace = Workspace::open(&path).unwrap();
        crate::workspace::activate(&ui, &mut state.borrow_mut(), workspace, false).unwrap();
        assert!(!state.borrow().assistant.loaded);
        crate::set_shell_language(&ui, 1);
        crate::workspace::refresh(&ui, &mut state.borrow_mut(), Some(key)).unwrap();
        ui.invoke_assistant_action(AssistantCommand::Toggle, 0, "".into());
        assert_eq!(ui.get_assistant_view().cards.row_count(), 2);
        assert_eq!(ui.get_assistant_view().messages.row_count(), 1);
        capture(&ui, "en-1024x640-assistant-chat.png");
        assert!(ui.get_assistant_view().retain);
        let text_index = ui
            .get_assistant_view()
            .cards
            .iter()
            .position(|card| !card.review)
            .unwrap();
        assert!(
            ui.get_assistant_view()
                .cards
                .row_data(text_index)
                .unwrap()
                .source
                .as_str()
                .contains("Final version 1")
        );
        ui.invoke_assistant_action(AssistantCommand::Open, text_index as i32, "".into());
        assert!(ui.get_ai_task_view().historical && ui.get_ai_task_view().notice.is_empty());
        assert_eq!(ui.get_ai_task_view().sources.row_count(), 1);
        capture(&ui, "en-1024x640-assistant-reopened-result.png");
        ui.invoke_ai_task_action(crate::AiTaskCommand::Cancel, 0);
        ui.invoke_assistant_action(AssistantCommand::Toggle, 0, "".into());
        let review_index = ui
            .get_assistant_view()
            .cards
            .iter()
            .position(|card| card.review)
            .unwrap();
        ui.invoke_assistant_action(AssistantCommand::Open, review_index as i32, "".into());
        assert_eq!(ui.get_page(), 8);
        ui.invoke_assistant_action(AssistantCommand::Toggle, 0, "".into());
        ui.invoke_assistant_action(AssistantCommand::Settings, 0, "".into());
        assert_eq!(ui.get_page(), 6);
        capture(&ui, "en-1024x640-assistant-settings.png");
        ui.invoke_assistant_action(AssistantCommand::Retain, 0, "".into());
        assert_eq!(ui.get_assistant_view().cards.row_count(), 0);
        assert_eq!(ui.get_assistant_view().messages.row_count(), 0);
        let session = state.borrow();
        let workspace = session.workspace.as_ref().unwrap();
        let history = workspace.ai_history().unwrap();
        assert!(!history.retain && history.entries.is_empty());
        assert_eq!(workspace.review(draft.id).unwrap().id, draft.id);
        ui.hide().unwrap();
    }

    fn capture(ui: &AppWindow, name: &str) {
        mock_elapsed_time(Duration::from_millis(400));
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/tmp/ui-snapshots");
        std::fs::create_dir_all(&root).unwrap();
        let shot = ui.window().take_snapshot().unwrap();
        let mut encoder = png::Encoder::new(
            std::fs::File::create(root.join(name)).unwrap(),
            shot.width(),
            shot.height(),
        );
        encoder.set_color(png::ColorType::Rgba);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(shot.as_bytes())
            .unwrap();
    }
}
