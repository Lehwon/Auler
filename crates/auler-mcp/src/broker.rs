use std::collections::{BTreeMap, BTreeSet};

use auler_domain::input::{InputDocument, SCHEMA_V1};
use auler_domain::model::{EquipmentNeed, InstructorId, Section, TermData, TermKey, TermSeason};
use auler_domain::resolve::{Issue, IssueKind, Severity};
use auler_store::{ReviewAccess, ReviewDraft, StoreError};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

pub(crate) const SCHEMA_TOOL: &str = "auler_get_input_schema";
pub(crate) const DATA_TOOL: &str = "auler_get_term_data";
pub(crate) const CHECK_TOOL: &str = "auler_validate_input";
pub(crate) const SUBMIT_TOOL: &str = "auler_submit_review";
pub(crate) const CLIENT_READY: &str = "_auler_client_ready";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CatalogKind {
    Calendar,
    Courses,
    Sections,
    Instructors,
    Groups,
    Rooms,
    Equipment,
}

impl CatalogKind {
    pub const ALL: [Self; 7] = [
        Self::Calendar,
        Self::Courses,
        Self::Sections,
        Self::Instructors,
        Self::Groups,
        Self::Rooms,
        Self::Equipment,
    ];
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Permissions {
    pub data: BTreeSet<CatalogKind>,
    pub validate: bool,
    pub submit: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ClientRequest {
    /// Client-supplied display name for the review history.
    pub client: String,
    pub name: String,
    pub arguments: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

impl ClientRequest {
    pub fn new(client: impl Into<String>, name: impl Into<String>, arguments: Value) -> Self {
        Self {
            client: client.into(),
            name: name.into(),
            arguments,
            request_id: None,
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ToolError {
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<Value>,
}

pub type ToolResult = Result<Value, ToolError>;

impl ToolError {
    pub(crate) fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            detail: None,
        }
    }

    pub(crate) fn unavailable() -> Self {
        Self::new(
            "connection_unavailable",
            "Open Auler and enable an MCP connection for the selected term. Copy the current connection settings if the scope changed.",
        )
    }
}

impl From<StoreError> for ToolError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::StaleRevision { expected, current } => {
                let mut error = Self::new(
                    "stale_reference",
                    "The workspace changed. Validate the input again before submitting a new review.",
                );
                error.detail =
                    Some(json!({"expected_revision": expected, "current_revision": current}));
                error
            }
            StoreError::ReviewRequestConflict => Self::new(
                "request_conflict",
                "The request ID was already used for a different submission. Use a new ID for a new draft.",
            ),
            StoreError::ReviewUnavailable | StoreError::WriterGone => Self::unavailable(),
            _ => Self::new(
                "workspace_error",
                "Auler could not read the requested term or prepare the review draft.",
            ),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NoArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DataArgs {
    term: TermKey,
    types: Vec<CatalogKind>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ValidateArgs {
    document: InputDocument,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubmitArgs {
    document: InputDocument,
    request_id: String,
    reference_revision: u64,
    summary: String,
}

pub(crate) struct Broker {
    access: ReviewAccess,
    permissions: Permissions,
}

impl Broker {
    pub(crate) fn new(access: ReviewAccess, permissions: Permissions) -> Self {
        Self {
            access,
            permissions,
        }
    }

    pub(crate) fn dispatch(&self, request: ClientRequest) -> ToolResult {
        if !self.access.is_active() {
            return Err(ToolError::unavailable());
        }
        if !short_text(&request.client, 96) {
            return Err(ToolError::new(
                "invalid_client",
                "Set a printable MCP client name in the initialization request.",
            ));
        }
        match request.name.as_str() {
            SCHEMA_TOOL => {
                arguments::<NoArgs>(request.arguments)?;
                Ok(json!({
                    "schema_id": SCHEMA_V1, "format": "markdown",
                    "term": self.access.term(), "reference_revision": self.access.revision()?,
                    "permissions": {
                        "data": self.permissions.data,
                        "validate": self.permissions.validate, "submit": self.permissions.submit,
                    },
                    "specification": include_str!("input-format.md")
                }))
            }
            DATA_TOOL => {
                let args = arguments::<DataArgs>(request.arguments)?;
                let requested: BTreeSet<_> = args.types.iter().copied().collect();
                if args.term != self.access.term() || !requested.is_subset(&self.permissions.data) {
                    return Err(outside_scope());
                }
                if requested.is_empty() || requested.len() != args.types.len() {
                    return Err(ToolError::new(
                        "invalid_arguments",
                        "Select at least one distinct catalog type.",
                    ));
                }
                let (revision, data) = self.access.snapshot()?;
                Ok(
                    json!({"term": args.term, "reference_revision": revision, "data": project(&data, requested)}),
                )
            }
            CHECK_TOOL => {
                if !self.permissions.validate {
                    return Err(outside_scope());
                }
                let args = arguments::<ValidateArgs>(request.arguments)?;
                self.check_document(&args.document)?;
                let draft = self.access.preview(args.document)?;
                Ok(review_summary(&draft))
            }
            SUBMIT_TOOL => {
                if !self.permissions.submit {
                    return Err(outside_scope());
                }
                let args = arguments::<SubmitArgs>(request.arguments)?;
                self.check_document(&args.document)?;
                if !short_text(&args.request_id, 128) || !short_text(&args.summary, 240) {
                    return Err(ToolError::new(
                        "invalid_arguments",
                        "Provide a non-empty request ID (up to 128 characters) and summary (up to 240 characters).",
                    ));
                }
                let draft = self.access.submit(
                    args.document,
                    request.client,
                    args.request_id,
                    args.reference_revision,
                    args.summary,
                )?;
                Ok(
                    json!({"review_id": draft.id, "request_id": draft.submission_id, "review": review_summary(&draft)}),
                )
            }
            _ => Err(ToolError::new(
                "unknown_tool",
                "Auler provides schema, catalog, validation and review submission tools.",
            )),
        }
    }

    fn check_document(&self, document: &InputDocument) -> Result<(), ToolError> {
        let term = self.access.term();
        if document.term.year != term.year
            || TermSeason::parse(&document.term.season) != Some(term.season)
        {
            return Err(outside_scope());
        }
        if document.schema != SCHEMA_V1 {
            return Err(ToolError::new(
                "unsupported_schema",
                "Use the auler.input.v1 document from auler_get_input_schema.",
            ));
        }
        Ok(())
    }
}

fn arguments<T: DeserializeOwned>(args: Value) -> Result<T, ToolError> {
    if !args.is_object() {
        return Err(ToolError::new(
            "invalid_arguments",
            "Tool arguments must be an object.",
        ));
    }
    serde_path_to_error::deserialize(args).map_err(|cause| {
        let mut error = ToolError::new(
            "invalid_arguments",
            "Check the tool input schema and the document format.",
        );
        error.detail =
            Some(json!({"path": cause.path().to_string(), "reason": cause.inner().to_string()}));
        error
    })
}

fn outside_scope() -> ToolError {
    ToolError::new(
        "outside_scope",
        "The selected term or action is outside the permissions shown in Auler's MCP settings.",
    )
}

pub(crate) fn short_text(value: &str, max: usize) -> bool {
    !value.trim().is_empty() && value.chars().count() <= max && !value.chars().any(char::is_control)
}

fn project(data: &TermData, types: BTreeSet<CatalogKind>) -> BTreeMap<CatalogKind, Value> {
    let courses: BTreeSet<_> = data.sections.iter().map(|section| section.course).collect();
    let instructors: BTreeSet<_> = data
        .sections
        .iter()
        .flat_map(|section| section.instructor_refs().copied())
        .collect();
    let groups: BTreeSet<_> = data
        .sections
        .iter()
        .flat_map(|section| section.groups.iter().map(|link| link.group))
        .collect();
    let include_people = types.contains(&CatalogKind::Instructors);
    let include_equipment = types.contains(&CatalogKind::Equipment);
    types.into_iter().map(|kind| {
        let rows = match kind {
            CatalogKind::Calendar => json!({
                "start": data.setup.start, "end": data.setup.end, "days": data.setup.days,
                "period_table": data.setup.periods, "rules": data.setup.rules,
            }),
            CatalogKind::Courses => Value::Array(data.courses.iter()
                .filter(|course| courses.contains(&course.id))
                .map(|course| json!({"code": course.code, "name": course.name}))
                .collect()),
            CatalogKind::Sections => Value::Array(data.sections.iter()
                .filter_map(|section| section_data(data, section, include_people, include_equipment))
                .collect()),
            CatalogKind::Instructors => Value::Array(data.instructors.iter()
                .filter(|instructor| instructors.contains(&instructor.id))
                .map(|instructor| json!({"code": instructor.code, "name": instructor.name}))
                .collect()),
            CatalogKind::Groups => Value::Array(data.groups.iter()
                .filter(|group| groups.contains(&group.id))
                .map(|group| json!({
                    "code": group.code, "name": group.name, "grade": group.grade, "track": group.track,
                })).collect()),
            CatalogKind::Rooms => Value::Array(data.rooms.iter()
                .map(|room| json!({
                    "building": room.key.building, "number": room.key.number, "kind": room.kind,
                    "total_seats": room.total_seats, "available_seats": room.available_seats,
                    "shared": room.shared, "schedule_checked": room.checked_on(data.setup.key),
                    "schedule_term": room.checked_on(data.setup.key).map(|_| data.setup.key.to_string()),
                })).collect()),
            CatalogKind::Equipment => Value::Array(data.equipment.iter()
                .map(|equipment| json!({"code": equipment.code, "name": equipment.name, "scope": equipment.scope}))
                .collect()),
        };
        (kind, rows)
    }).collect()
}

fn section_data(
    data: &TermData,
    section: &Section,
    include_people: bool,
    include_equipment: bool,
) -> Option<Value> {
    let course = data.course(section.course)?;
    let add_requirements = |out: &mut Value,
                            instructors: Option<&[InstructorId]>,
                            equipment: Option<&[EquipmentNeed]>| {
        if include_people && let Some(instructors) = instructors {
            out["instructors"] = Value::Array(
                instructors
                    .iter()
                    .filter_map(|id| {
                        let person = data.instructor(*id)?;
                        Some(json!({"code": person.code}))
                    })
                    .collect(),
            );
        }
        if include_equipment && let Some(equipment) = equipment {
            out["equipment"] = Value::Array(
                equipment
                    .iter()
                    .filter_map(|need| {
                        let kind = data.equipment_kind(need.equipment)?;
                        Some(json!({"code": kind.code, "quantity": need.quantity}))
                    })
                    .collect(),
            );
        }
    };
    let mut out = json!({
        "course": course.code, "section": section.code,
        "kind": section.kind, "room_kind": section.room_kind,
        "weekly_periods": section.weekly_periods(), "split": section.split,
    });
    add_requirements(
        &mut out,
        Some(&section.instructors),
        Some(&section.equipment),
    );
    let mut overrides = Vec::new();
    for row in &section.part_requirements {
        let mut fields = json!({});
        if let Some(kind) = row.room_kind {
            fields["room_kind"] = json!(kind);
        }
        add_requirements(
            &mut fields,
            row.instructors.as_deref(),
            row.equipment.as_deref(),
        );
        if fields.as_object().is_some_and(|fields| !fields.is_empty()) {
            fields["part"] = json!(row.part);
            overrides.push(fields);
        }
    }
    if !overrides.is_empty() {
        out["part_requirements"] = Value::Array(overrides);
    }
    Some(out)
}

fn review_summary(draft: &ReviewDraft) -> Value {
    let mut issues: Vec<_> = draft.issues.iter().map(diagnostic).collect();
    let rows: Vec<_> = draft.items.iter().map(|row| {
        issues.extend(row.item.issues.iter().map(diagnostic));
        json!({"path": row.item.path, "disposition": row.item.disposition(), "source": row.item.source})
    }).collect();
    json!({
        "term": draft.term, "reference_revision": draft.base_revision,
        "term_finalized": draft.term_finalized, "counts": draft.counts(),
        "rows": rows, "issues": issues,
    })
}

fn diagnostic(issue: &Issue) -> Value {
    let severity = match issue.severity() {
        Severity::Error => "error",
        Severity::NeedsReview => "needs_review",
    };
    let mut info = json!({"path": issue.path, "code": issue.kind.code(), "severity": severity, "source": issue.source});
    let detail = match &issue.kind {
        IssueKind::SplitMismatch { weekly, split_sum } => {
            json!({"weekly": weekly, "split_sum": split_sum})
        }
        IssueKind::UnknownReference { key } => json!({"key": key}),
        IssueKind::DuplicateRow {
            key, other_path, ..
        } => json!({"key": key, "other_path": other_path}),
        IssueKind::InvalidValue { value } => json!({"value": value}),
        IssueKind::Unresolved { what, reason } => json!({"what": what, "reason": reason}),
        _ => Value::Null,
    };
    if !detail.is_null() {
        info["detail"] = detail;
    }
    info
}
