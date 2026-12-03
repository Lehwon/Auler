#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use std::io;
    use std::process::ExitCode;

    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let [flag, id] = arguments.as_slice() else {
        eprintln!("Usage: auler-mcp --endpoint <connection ID copied from Auler>");
        return ExitCode::from(2);
    };
    let Some(endpoint) = id
        .to_str()
        .and_then(auler_mcp::Endpoint::parse)
        .filter(|_| flag == "--endpoint")
    else {
        eprintln!("Use the connection settings copied from Auler.");
        return ExitCode::from(2);
    };
    match auler_mcp::stdio::serve(io::stdin().lock(), io::stdout().lock(), |request| {
        auler_mcp::call(&endpoint, request)
    }) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("Auler MCP stdio stopped: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(windows))]
fn main() -> std::process::ExitCode {
    eprintln!("Auler's named-pipe host is available on Windows.");
    std::process::ExitCode::from(2)
}
