//! Create a finalized backup from one of Auler's fictional departments for the workflow benchmark.

use std::ffi::OsStr;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use auler_domain::resolve::resolve;
use auler_engine::{LocalSolver, SolveOptions, Solver};
use auler_store::{ChangeMeta, Workspace};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1);
    let document = match args.next().as_deref().and_then(OsStr::to_str) {
        Some("reference") => auler_samples::reference(),
        Some("stress") => auler_samples::stress(),
        _ => return Err("Expected the reference or stress fixture".into()),
    };
    let destination = args
        .next()
        .map(PathBuf::from)
        .filter(|path| path.extension().is_some_and(|ext| ext == "auler-backup"))
        .ok_or("Expected an output .auler-backup path")?;
    let mut data = resolve(&document).map_err(|error| format!("Sample data: {error:?}"))?;
    let result = LocalSolver.solve(
        &data,
        SolveOptions::default(),
        &AtomicBool::new(false),
        &mut |_| {},
    );
    if result.placements.len() != data.meetings().count() {
        return Err("The sample timetable did not solve completely".into());
    }
    data.placements = result.placements;
    let term = data.setup.key;
    let directory = tempfile::tempdir()?;
    let path = directory.path().join("fixture.auler");
    let workspace = Workspace::create(&path, "Synthetic department")?;
    workspace.import_term(data, ChangeMeta::direct("Fictional data"))?;
    workspace.finalize_checked(
        term,
        workspace.revision()?,
        true,
        ChangeMeta::direct("Benchmark snapshot"),
    )?;
    Workspace::backup_file(path, &destination)?;
    println!("{}", destination.display());
    Ok(())
}
