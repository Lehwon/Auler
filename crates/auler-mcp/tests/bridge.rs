#![cfg(windows)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};

use auler_domain::code::CourseCode;
use auler_domain::input::InputDocument;
use auler_domain::model::{Course, CourseId, TermKey, TermSeason};
use auler_domain::resolve::resolve;
use auler_mcp::{
    CatalogKind, ClientRequest, Endpoint, Host, Permissions, RequestOutcome, ToolResult, call,
};
use auler_store::{ChangeMeta, Op, Origin, Record, Workspace};
use serde_json::{Value, json};

const SCHEMA: &str = "auler_get_input_schema";
const DATA: &str = "auler_get_term_data";
const CHECK: &str = "auler_validate_input";
const SUBMIT: &str = "auler_submit_review";

fn fixture() -> (tempfile::TempDir, Workspace, TermKey) {
    let dir = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::create(dir.path().join("sample.auler"), "Fictional department").unwrap();
    let input = InputDocument::from_json(include_str!("../../../samples/reference.json")).unwrap();
    let data = resolve(&input).unwrap();
    let term = data.setup.key;
    workspace
        .import_term(data, ChangeMeta::direct("Synthetic test semester"))
        .unwrap();
    (dir, workspace, term)
}

fn request(endpoint: &Endpoint, name: &str, arguments: Value) -> ToolResult {
    call(endpoint, ClientRequest::new("Mock client", name, arguments))
}

fn proposal(term: TermKey) -> Value {
    json!({
        "schema": "auler.input.v1", "term": term,
        "courses": [{"code":"MCP101", "name":"제안 과목", "source":{"file":"source.xlsx", "sheet":"Courses", "row":9}}]
    })
}

#[test]
fn stdio_child_serves_four_tools_and_registers_only_a_review_draft() {
    let (_dir, workspace, term) = fixture();
    let revision = workspace.revision().unwrap();
    let host = Host::start(
        workspace.review_access(term).unwrap(),
        Permissions {
            data: [CatalogKind::Calendar, CatalogKind::Sections].into(),
            validate: true,
            submit: true,
        },
    )
    .unwrap();
    let input = proposal(term);
    let args = json!({"document":input, "request_id":"convert-01", "reference_revision":revision, "summary":"Proposed course from the sample worksheet"});
    let output = process(
        host.endpoint(),
        &[
            rpc(
                1,
                "initialize",
                json!({"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"Fictional MCP client","version":"1"}}),
            ),
            json!({"jsonrpc":"2.0", "method":"notifications/initialized"}),
            rpc(2, "tools/list", json!({})),
            tool(3, SCHEMA, json!({})),
            tool(4, DATA, json!({"term":term, "types":["sections"]})),
            tool(5, CHECK, json!({"document":input})),
            tool(6, SUBMIT, args.clone()),
            tool(7, SUBMIT, args),
            tool(8, "auler_finalize", json!({"term":term})),
        ],
    );
    assert_eq!(output.len(), 8);
    assert_eq!(output[0]["result"]["protocolVersion"], "2025-11-25");
    let names: Vec<_> = output[1]["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, [SCHEMA, DATA, CHECK, SUBMIT]);
    let structured = |index: usize| &output[index]["result"]["structuredContent"];
    assert_eq!(structured(2)["schema_id"], "auler.input.v1");
    assert_eq!(structured(2)["reference_revision"], revision);
    assert!(
        structured(2)["specification"]
            .as_str()
            .unwrap()
            .contains("leading zeros")
    );
    let section = structured(3)["data"]["sections"].as_array().unwrap();
    assert_eq!(section.len(), 42);
    assert!(section.iter().any(|row| row["section"] == "01"));
    assert!(
        section
            .iter()
            .all(|row| row.get("id").is_none() && row.get("instructors").is_none())
    );
    assert_eq!(structured(4)["reference_revision"], revision);
    assert_eq!(structured(4)["counts"]["new"], 1);
    let id = structured(5)["review_id"].as_i64().unwrap();
    assert_eq!(structured(6)["review_id"], id);
    assert_eq!(output[7]["error"]["code"], -32602);
    assert_eq!(workspace.reviews().unwrap().len(), 1);
    let draft = workspace.review(id).unwrap();
    assert_eq!(draft.origin, Origin::Mcp);
    assert_eq!(draft.submitted_by, "Fictional MCP client");
    assert_eq!(
        draft.document.courses[0].source.as_ref().unwrap().row,
        Some(9)
    );
    assert_eq!(workspace.revision().unwrap(), revision);
    assert!(
        workspace
            .load_term(term)
            .unwrap()
            .courses
            .iter()
            .all(|row| row.code.as_str() != "MCP101")
    );
    assert!(workspace.finalized(term).unwrap().is_empty());
}

#[test]
fn section_meeting_requirements_follow_the_requested_catalog_scope() {
    use auler_domain::model::{PartRequirements, RoomKind};
    let (_dir, workspace, term) = fixture();
    let data = workspace.load_term(term).unwrap();
    let mut section = data
        .sections
        .iter()
        .find(|s| s.split.len() > 1)
        .unwrap()
        .clone();
    let course = &data.course(section.course).unwrap().code;
    let number = section.code.clone();
    section.part_requirements.push(PartRequirements {
        part: 2,
        room_kind: Some(RoomKind::Lab),
        instructors: Some(vec![data.instructors[1].id]),
        equipment: Some(vec![]),
    });
    workspace
        .apply(
            Some(term),
            vec![Op::Put(Record::Section(section))],
            ChangeMeta::direct("Practical meeting"),
        )
        .unwrap();
    let host = Host::start(
        workspace.review_access(term).unwrap(),
        Permissions {
            data: [
                CatalogKind::Sections,
                CatalogKind::Instructors,
                CatalogKind::Equipment,
            ]
            .into(),
            ..Default::default()
        },
    )
    .unwrap();
    for include_details in [false, true] {
        let types = if include_details {
            json!(["sections", "instructors", "equipment"])
        } else {
            json!(["sections"])
        };
        let result = request(host.endpoint(), DATA, json!({"term": term, "types": types})).unwrap();
        let section = result["data"]["sections"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["course"] == course.as_str() && s["section"] == number.as_str())
            .unwrap();
        let meeting = &section["part_requirements"][0];
        assert_eq!(meeting["part"], 2);
        assert_eq!(meeting["room_kind"], "lab");
        for row in [section, meeting] {
            assert_eq!(row.get("instructors").is_some(), include_details);
            assert_eq!(row.get("equipment").is_some(), include_details);
        }
        if include_details {
            assert_eq!(
                meeting["instructors"][0]["code"],
                data.instructors[1].code.as_str()
            );
            assert_eq!(meeting["equipment"], json!([]));
        }
    }
}

#[test]
fn scope_rejects_other_terms_disallowed_fields_and_revoked_connections() {
    let (_dir, workspace, term) = fixture();
    let host = Host::start(
        workspace.review_access(term).unwrap(),
        Permissions {
            data: [CatalogKind::Calendar].into(),
            validate: false,
            submit: false,
        },
    )
    .unwrap();
    let endpoint = host.endpoint().clone();
    let wrong_term = TermKey {
        year: term.year + 1,
        season: TermSeason::First,
    };
    for (name, args) in [
        (DATA, json!({"term":wrong_term, "types":["calendar"]})),
        (DATA, json!({"term":term, "types":["rooms"]})),
        (CHECK, json!({"document":proposal(term)})),
        (
            SUBMIT,
            json!({"document":proposal(term), "request_id":"unauthorized", "reference_revision":1, "summary":"Outside scope"}),
        ),
    ] {
        assert_eq!(
            request(&endpoint, name, args).unwrap_err().code,
            "outside_scope"
        );
    }
    assert_eq!(
        request(&endpoint, SCHEMA, json!({"path":"C:\\example.xlsx"}))
            .unwrap_err()
            .code,
        "invalid_arguments"
    );
    assert_eq!(
        request(&endpoint, "finalize", json!({})).unwrap_err().code,
        "unknown_tool"
    );
    drop(host);
    assert_eq!(
        request(&endpoint, SCHEMA, json!({})).unwrap_err().code,
        "connection_unavailable"
    );

    let replacement = Host::start(
        workspace.review_access(term).unwrap(),
        Permissions::default(),
    )
    .unwrap();
    assert_ne!(replacement.endpoint(), &endpoint);
    assert_eq!(
        request(replacement.endpoint(), SCHEMA, json!({})).unwrap()["schema_id"],
        "auler.input.v1"
    );
    drop(workspace);
    assert_eq!(
        request(replacement.endpoint(), SCHEMA, json!({}))
            .unwrap_err()
            .code,
        "connection_unavailable"
    );
}

#[test]
fn legacy_stdio_returns_scope_and_actionable_errors_as_text() {
    let (_dir, workspace, term) = fixture();
    let host = Host::start(
        workspace.review_access(term).unwrap(),
        Permissions {
            data: [CatalogKind::Calendar].into(),
            validate: true,
            submit: false,
        },
    )
    .unwrap();
    let output = process(
        host.endpoint(),
        &[
            rpc(
                1,
                "initialize",
                json!({"protocolVersion":"2024-11-05","capabilities":{},"clientInfo":{"name":"Legacy client","version":"1"}}),
            ),
            json!({"jsonrpc":"2.0", "method":"notifications/initialized"}),
            json!({"jsonrpc":"2.0", "id":"client-reply", "result":{}}),
            tool(2, SCHEMA, json!({})),
            tool(3, CHECK, json!([])),
            tool(
                4,
                CHECK,
                json!({"document":{"schema":"auler.input.v1", "term":{"year":"wrong", "season":"1"}}}),
            ),
        ],
    );
    assert_eq!(output.len(), 4);
    assert_eq!(output[0]["result"]["protocolVersion"], "2024-11-05");
    let text = |i: usize| -> Value {
        let result = &output[i]["result"];
        assert!(result.get("structuredContent").is_none());
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    };
    assert_eq!(text(1)["term"], json!(term));
    assert_eq!(text(1)["reference_revision"], workspace.revision().unwrap());
    assert_eq!(text(1)["permissions"]["data"], json!(["calendar"]));
    assert_eq!(text(1)["permissions"]["submit"], false);
    assert_eq!(text(2)["code"], "invalid_arguments");
    assert_eq!(output[2]["result"]["isError"], true);
    assert_eq!(text(3)["detail"]["path"], "document.term.year");
}

#[test]
fn host_reports_live_stdio_clients_and_metadata_only_for_recent_requests() {
    let (_dir, workspace, term) = fixture();
    let host = Host::start(
        workspace.review_access(term).unwrap(),
        Permissions {
            submit: true,
            ..Permissions::default()
        },
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_auler-mcp"))
        .args(["--endpoint", host.endpoint().id()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    let mut output = BufReader::new(child.stdout.take().unwrap());
    for message in [
        rpc(
            1,
            "initialize",
            json!({"protocolVersion":"2025-11-25", "capabilities":{}, "clientInfo":{"name":"Fictional external client", "version":"1"}}),
        ),
        json!({"jsonrpc":"2.0", "method":"notifications/initialized"}),
        tool(2, DATA, json!({"term":term,"types":["rooms"]})),
        tool(
            3,
            SUBMIT,
            json!({"document":proposal(term),"request_id":"MCP-TEST-009","reference_revision":workspace.revision().unwrap(),"summary":"Fictional proposal"}),
        ),
    ] {
        writeln!(input, "{message}").unwrap();
    }
    let mut response = String::new();
    for _ in 0..3 {
        response.clear();
        assert_ne!(output.read_line(&mut response).unwrap(), 0);
    }
    let snapshot = host.activity();
    assert!(snapshot.running);
    assert_eq!(snapshot.clients, ["Fictional external client"]);
    assert_eq!(snapshot.requests.len(), 2);
    assert_eq!(
        snapshot.requests[0].request_id.as_deref(),
        Some("MCP-TEST-009")
    );
    assert_eq!(snapshot.requests[0].outcome, RequestOutcome::ReviewPending);
    assert!(snapshot.requests[0].review_id.is_some());
    assert_eq!(snapshot.requests[1].request_id.as_deref(), Some("2"));
    assert_eq!(snapshot.requests[1].outcome, RequestOutcome::Denied);
    drop(input);
    assert!(child.wait().unwrap().success());
    let snapshot = host.activity();
    assert!(snapshot.clients.is_empty());
    assert_eq!(snapshot.requests.len(), 2);
}

#[test]
fn stale_references_and_request_id_conflicts_never_create_another_draft() {
    let (_dir, workspace, term) = fixture();
    let initial = workspace.revision().unwrap();
    let host = Host::start(
        workspace.review_access(term).unwrap(),
        Permissions {
            submit: true,
            validate: true,
            ..Permissions::default()
        },
    )
    .unwrap();
    let endpoint = host.endpoint();
    let original = json!({"document":proposal(term), "request_id":"same-request", "reference_revision":initial, "summary":"Review test"});
    let id = request(endpoint, SUBMIT, original.clone()).unwrap()["review_id"].clone();
    let mut modified = original.clone();
    modified["document"]["courses"][0]["name"] = json!("Different submission");
    assert_eq!(
        request(endpoint, SUBMIT, modified).unwrap_err().code,
        "request_conflict"
    );
    let mut modified = original.clone();
    modified["summary"] = json!("Different summary");
    assert_eq!(
        request(endpoint, SUBMIT, modified).unwrap_err().code,
        "request_conflict"
    );

    workspace
        .apply(
            None,
            vec![Op::Put(Record::Course(Course {
                id: CourseId(9000),
                code: CourseCode::new("LOCAL-1").unwrap(),
                name: "Local user change".into(),
            }))],
            ChangeMeta::direct("Local change"),
        )
        .unwrap();
    let mut stale = original.clone();
    stale["request_id"] = json!("new-request");
    assert_eq!(
        request(endpoint, SUBMIT, stale).unwrap_err().code,
        "stale_reference"
    );
    assert_eq!(
        request(endpoint, SUBMIT, original).unwrap()["review_id"],
        id
    );
    assert_eq!(workspace.reviews().unwrap().len(), 1);
}

fn process(endpoint: &Endpoint, messages: &[Value]) -> Vec<Value> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_auler-mcp"))
        .args(["--endpoint", endpoint.id()])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(b"\r\n").unwrap();
    for message in messages {
        writeln!(input, "{message}").unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn rpc(id: u64, method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0", "id":id, "method":method, "params":params})
}

fn tool(id: u64, name: &str, args: Value) -> Value {
    rpc(id, "tools/call", json!({"name":name,"arguments":args}))
}
