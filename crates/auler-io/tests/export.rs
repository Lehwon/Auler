use std::collections::BTreeSet;
use std::io::Cursor;
use std::sync::atomic::AtomicBool;

use auler_domain::input::InputDocument;
use auler_domain::resolve::resolve;
use auler_engine::{LocalSolver, SolveOptions, Solver};
use auler_io::export::{Fields, Grouping, Language, Layout, Snapshot, View};
use auler_store::{ChangeMeta, Op, Record, Workspace};
use calamine::{Data, Reader, Xlsx};

#[test]
fn mixed_section_keeps_its_weekly_room_equipment_and_instructors_through_export() {
    use auler_domain::model::{MeetingRef, Placement, RoomKind};
    use auler_domain::time::Weekday;
    let input = serde_json::json!({
        "schema":"auler.input.v1","term":{"year":2027,"season":"1"},
        "setup":{"days":["mon"],"periods":[
            {"label":"1","start":"09:00","end":"09:50"},{"label":"2","start":"10:00","end":"10:50"},
            {"label":"3","start":"11:00","end":"11:50"}]},
        "equipment":[{"code":"PC","name":"PC","scope":"per_person"}],
        "rooms":[{"building":"A","number":"101","kind":"lecture","total_seats":30},
            {"building":"A","number":"201","kind":"lab","total_seats":30,"equipment":[{"code":"PC","owned":20}]},
            {"building":"A","number":"202","kind":"lab","total_seats":30}],
        "instructors":[{"code":"P1","name":"Lee"},{"code":"P2","name":"Kim"}],
        "courses":[{"code":"C1","name":"Design"},{"code":"C2","name":"Seminar"}],
        "sections":[{"course":"C1","section":"01","kind":"mixed","enrollment":20,"weekly_periods":3,"split":[2,1],
          "room_kind":"lecture","instructors":[{"code":"P1"}],
          "part_requirements":[{"part":2,"room_kind":"lab","equipment":[{"code":"PC","quantity":1}],"instructors":[{"code":"P2"}]}]},
          {"course":"C2","section":"01","kind":"lecture","enrollment":15,"weekly_periods":1,"room_kind":"lecture","instructors":[{"code":"P1"}]}]
    });
    let mut data = resolve(&InputDocument::from_json(&input.to_string()).unwrap()).unwrap();
    let section = &data.sections[0];
    let [theory, lab] = [0, 1].map(|part| MeetingRef {
        section: section.id,
        part,
    });
    let position = |meeting, room: usize| Placement {
        meeting,
        day: Weekday::Mon,
        start: 0,
        room: Some(data.rooms[room].id),
        locked: false,
    };
    let concurrent = position(data.sections[1].meetings().next().unwrap(), 0);
    let evaluator = auler_engine::Evaluator::new(&data);
    assert!(
        !evaluator
            .evaluate(&position(theory, 0), std::slice::from_ref(&concurrent))
            .can_assign()
    );
    assert!(
        evaluator
            .evaluate(&position(lab, 1), &[concurrent])
            .can_assign()
    );
    assert!(!evaluator.evaluate(&position(lab, 0), &[]).can_assign());
    assert!(!evaluator.evaluate(&position(lab, 2), &[]).can_assign());
    let solved = LocalSolver.solve(
        &data,
        SolveOptions::default(),
        &AtomicBool::new(false),
        &mut |_| {},
    );
    assert!(solved.unassigned.is_empty());
    data.placements = solved.placements;
    let term = data.setup.key;
    let directory = tempfile::tempdir().unwrap();
    let workspace = Workspace::create(directory.path().join("split.auler"), "Design").unwrap();
    workspace
        .import_term(data, ChangeMeta::direct("mixed section"))
        .unwrap();
    workspace
        .finalize_checked(
            term,
            workspace.revision().unwrap(),
            true,
            ChangeMeta::direct("final"),
        )
        .unwrap();
    let snapshot = Snapshot::load(&workspace, term, 1).unwrap();
    let saved = workspace.load_term(term).unwrap();
    let teacher = saved
        .instructors
        .iter()
        .find(|p| p.code.as_str() == "P2")
        .unwrap();
    let meetings = snapshot.meetings(View::Instructor(teacher.id));
    assert_eq!(meetings.len(), 1);
    assert_eq!(meetings[0].placement.meeting.part, 1);
    assert_eq!(meetings[0].room.kind, RoomKind::Lab);
    assert_eq!(meetings[0].room.key.number, "201");
    assert_eq!(snapshot.instructors(meetings[0]), "Kim");
    let workbook = snapshot
        .xlsx(
            View::Instructor(teacher.id),
            Language::En,
            Layout::List,
            Fields::default(),
        )
        .unwrap();
    let mut xlsx = Xlsx::new(Cursor::new(workbook)).unwrap();
    let sheet = xlsx.worksheet_range("Timetable").unwrap();
    let mut rows = sheet.rows().skip(4);
    let row = rows.next().unwrap();
    assert_eq!(row[6], Data::String("Kim".into()));
    assert_eq!(row[7], Data::String(meetings[0].room.key.to_string()));
    assert!(rows.next().is_none());
}

#[test]
fn outputs_keep_the_selected_finalization_and_only_include_shared_fields() {
    let fixture = include_str!("../../../samples/reference.json");
    let mut data = resolve(&InputDocument::from_json(fixture).unwrap()).unwrap();
    let term = data.setup.key;
    let selected = data
        .constraints
        .iter_mut()
        .find(|item| item.is_active())
        .unwrap();
    selected.note = Some("private-note-sentinel".into());
    selected.text = Some("private-request-sentinel".into());
    selected.confirmed_by = Some("private-actor-sentinel".into());
    let condition = selected.id;
    data.rooms[0].info_source = Some("private-source-sentinel".into());
    let solved = LocalSolver.solve(
        &data,
        SolveOptions::default(),
        &AtomicBool::new(false),
        &mut |_| {},
    );
    assert!(solved.unassigned.is_empty());
    data.placements = solved.placements;

    let directory = tempfile::tempdir().unwrap();
    let workspace =
        Workspace::create(directory.path().join("export.auler"), "Export fixture").unwrap();
    let meta = || ChangeMeta::direct("Export fixture");
    workspace.import_term(data, meta()).unwrap();
    assert!(Snapshot::load(&workspace, term, 1).is_err());
    workspace
        .finalize_checked(term, workspace.revision().unwrap(), true, meta())
        .unwrap();
    let original = Snapshot::load(&workspace, term, 1).unwrap();
    let meeting = original.meetings(View::All)[0];

    let workbook = original
        .xlsx(View::All, Language::En, Layout::List, Fields::default())
        .unwrap();
    let mut xlsx = Xlsx::new(Cursor::new(workbook)).unwrap();
    let sheet = xlsx.worksheet_range("Timetable").unwrap();
    let mut rows = sheet.rows().skip(4);
    let first = rows.next().unwrap();
    let value = |i: usize| match &first[i] {
        Data::String(text) => text.as_str(),
        cell => panic!("Unexpected cell {cell:?}"),
    };
    assert_eq!(value(0), Language::En.day(meeting.placement.day));
    assert_eq!(value(1), meeting.first.start.to_string());
    assert_eq!(value(2), meeting.last.end.to_string());
    assert_eq!(value(3), meeting.course.code.as_str());
    assert_eq!(value(4), meeting.section.code.as_str());
    assert_eq!(value(7), meeting.room.key.to_string());
    assert_eq!(rows.count() + 1, 68);
    let grid = original.table(
        View::Room(meeting.room.id),
        Language::Ko,
        Layout::Grid,
        Fields::default(),
    );
    let column = grid
        .headings
        .iter()
        .position(|title| title == meeting.placement.day.ko())
        .unwrap();
    assert!(
        grid.rows[usize::from(meeting.placement.start)][column]
            .contains(meeting.section.code.as_str())
    );
    assert!(
        original
            .views(Grouping::Year)
            .iter()
            .any(|view| !original.meetings(*view).is_empty())
    );
    assert!(
        original
            .views(Grouping::Instructor)
            .iter()
            .any(|view| !original.meetings(*view).is_empty())
    );

    let handover = original.handover(&BTreeSet::from([condition])).unwrap();
    assert!(!String::from_utf8_lossy(&handover).contains("-sentinel"));
    let json: serde_json::Value = serde_json::from_slice(&handover).unwrap();
    assert_eq!(json["constraints"].as_array().unwrap().len(), 1);
    assert_eq!(json["placements"].as_array().unwrap().len(), 68);
    assert_eq!(json["finalized_version"], 1);
    assert!(json.get("token").is_none());
    compare_submission(&original);

    workspace.start_correction(term, meta()).unwrap();
    let mut course = meeting.course.clone();
    course.name = "Changed in the second publication".into();
    workspace
        .apply(None, vec![Op::Put(Record::Course(course))], meta())
        .unwrap();
    workspace
        .finalize_checked(term, workspace.revision().unwrap(), true, meta())
        .unwrap();
    let old = Snapshot::load(&workspace, term, 1).unwrap();
    let new = Snapshot::load(&workspace, term, 2).unwrap();
    assert_eq!(old.meetings(View::All)[0].course.name, meeting.course.name);
    assert_eq!(
        new.meetings(View::All)[0].course.name,
        "Changed in the second publication"
    );

    #[cfg(all(feature = "pdf", windows))]
    save_comparison_files(&old, &new);
}

fn compare_submission(snapshot: &Snapshot) {
    use auler_io::submission::{EXAMPLE, Error, Profile};
    let report = Profile::default().prepare(snapshot).unwrap();
    assert_eq!(report.table.rows.len(), 68);
    let (text, invalid) = encoding_rs::EUC_KR.decode_without_bom_handling(&report.bytes);
    assert!(!invalid);
    assert!(text.starts_with(
        "학수번호,분반,수업차수,요일코드,시작교시,종료교시,시작시각,종료시각,건물,호실\r\n"
    ));
    let mut parsed = csv::Reader::from_reader(text.as_bytes());
    for (record, meeting) in parsed.records().zip(snapshot.meetings(View::All)) {
        let record = record.unwrap();
        assert_eq!(&record[0], meeting.course.code.as_str());
        assert_eq!(&record[1], meeting.section.code.as_str());
        assert_eq!(
            &record[3],
            format!("{:02}", meeting.placement.day.index() + 1)
        );
        let start = u16::from(meeting.placement.start) + 1;
        assert_eq!(&record[4], format!("{start:02}"));
        assert_eq!(
            &record[5],
            format!("{:02}", start + u16::from(meeting.span) - 1)
        );
        assert_eq!(&record[6], meeting.first.start.to_string());
        assert_eq!(&record[7], meeting.last.end.to_string());
        assert_eq!(&record[8], meeting.room.key.building);
        assert_eq!(&record[9], meeting.room.key.number);
    }

    let mut custom: serde_json::Value = serde_json::from_str(EXAMPLE).unwrap();
    custom["encoding"] = "utf-8".into();
    custom["include_headers"] = false.into();
    custom["columns"].as_array_mut().unwrap().reverse();
    let utf8 = Profile::from_json(&serde_json::to_vec(&custom).unwrap())
        .unwrap()
        .prepare(snapshot)
        .unwrap();
    assert_eq!(utf8.table.headings[0], "호실");
    let first = snapshot.meetings(View::All)[0];
    assert!(
        std::str::from_utf8(&utf8.bytes)
            .unwrap()
            .starts_with(&format!(
                "{},{}",
                first.room.key.number, first.room.key.building
            ))
    );

    custom["period_codes"] = serde_json::json!({});
    assert!(matches!(
        Profile::from_json(&serde_json::to_vec(&custom).unwrap())
            .unwrap()
            .prepare(snapshot),
        Err(Error::MissingPeriod(_))
    ));
    let bad = EXAMPLE.replace("학수번호", "학수번호 🧪");
    assert!(matches!(
        Profile::from_json(bad.as_bytes())
            .unwrap()
            .prepare(snapshot),
        Err(Error::Unrepresentable { row: 1, column: 1 })
    ));
    let duplicate = EXAMPLE.replace("\"mon\": \"01\"", "\"mon\": \"01\", \"mon\": \"02\"");
    assert!(matches!(
        Profile::from_json(duplicate.as_bytes()),
        Err(Error::InvalidJson(_))
    ));

    let directory =
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("ui-snapshots/export-files");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::write(directory.join("v1-school-cp949.csv"), report.bytes).unwrap();
    std::fs::write(directory.join("v1-school-utf8.csv"), utf8.bytes).unwrap();
}

#[cfg(all(feature = "pdf", windows))]
fn save_comparison_files(old: &Snapshot, new: &Snapshot) {
    use auler_io::pdf::{Preview, TimetableOptions, timetable};

    let directory =
        std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("ui-snapshots/export-files");
    std::fs::create_dir_all(&directory).unwrap();
    let list = TimetableOptions {
        locale: Language::En,
        target: View::All,
        layout: Layout::List,
        fields: Fields::default(),
        landscape: true,
    };
    let preview = Some(Preview {
        index: 0,
        width: None,
    });
    let first = timetable(old, &list, preview).unwrap();
    assert!(first.pages > 1 && first.pdf.starts_with(b"%PDF"));
    std::fs::write(directory.join("v1-en-list.pdf"), first.pdf).unwrap();
    std::fs::write(
        directory.join("v1-en-list.xlsx"),
        old.xlsx(list.target, list.locale, list.layout, list.fields)
            .unwrap(),
    )
    .unwrap();
    let grid = TimetableOptions {
        locale: Language::Ko,
        layout: Layout::Grid,
        ..list
    };
    let latest = timetable(new, &grid, preview).unwrap();
    std::fs::write(directory.join("v2-ko-grid.pdf"), latest.pdf).unwrap();
    std::fs::write(
        directory.join("v2-ko-grid.xlsx"),
        new.xlsx(grid.target, grid.locale, grid.layout, grid.fields)
            .unwrap(),
    )
    .unwrap();
    std::fs::write(
        directory.join("v2-handover.json"),
        new.handover(&BTreeSet::new()).unwrap(),
    )
    .unwrap();
}
