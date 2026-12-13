use clap::Parser;

fn main() -> std::process::ExitCode {
    let args: Vec<_> = std::env::args_os().collect();
    if args
        .get(1)
        .is_some_and(|a| a == orochi::decision::local::SERVE_FLAG)
    {
        return orochi::decision::local::serve(&args[2..]);
    }
    if args.get(1).is_some_and(|a| a == orochi::notify::work::FLAG) {
        return orochi::notify::work::serve(&args[2..]);
    }
    #[cfg(unix)]
    {
        if args
            .get(1)
            .is_some_and(|a| a == orochi::process::SUPERVISE_FLAG)
        {
            return orochi::process::supervise(&args[2..]);
        }
        if args.get(1).is_some_and(|a| a == orochi::keeper::FLAG) {
            return orochi::keeper::serve(&args[2..]);
        }
        if args
            .get(1)
            .is_some_and(|a| a == orochi::mailbox::SERVE_FLAG)
        {
            return orochi::mailbox::serve(&args[2..]);
        }
        if args
            .get(1)
            .is_some_and(|a| a == orochi::browser::BROKER_FLAG)
        {
            return orochi::browser::serve_broker(&args[2..]);
        }
        if args.get(1).is_some_and(|a| a == orochi::browser::MCP_FLAG) {
            return orochi::browser::serve_mcp(&args[2..]);
        }
        if args
            .get(1)
            .is_some_and(|a| a == orochi::simulator::MCP_FLAG)
        {
            return orochi::simulator::serve_mcp(&args[2..]);
        }
        if args.get(1).is_some_and(|a| a == orochi::emulator::MCP_FLAG) {
            return orochi::emulator::serve_mcp(&args[2..]);
        }
        if args
            .get(1)
            .is_some_and(|a| a == orochi::sandbox::runner::SERVE_FLAG)
        {
            return orochi::sandbox::runner::serve(&args[2..]);
        }
    }
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("orochi: {error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    match runtime.block_on(orochi::cli::execute(orochi::cli::Cli::parse())) {
        Ok(code) => std::process::ExitCode::from(code),
        Err(error) => {
            eprintln!("orochi: {error:#}");
            std::process::ExitCode::FAILURE
        }
    }
}
