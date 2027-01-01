use clap::Parser;

/// On macOS a concurrent spawn can inherit the write end of a pipe between pipe()
/// and setting FD_CLOEXEC. In a parallel run this kept a finished git command's
/// stderr open for the lifetime of an ACP worker, blocking the thread driving both.
/// The internal workers communicate over standard IO or sockets. Run before starting
/// any threads or opening the lease, and leave the directory iterator's own fd alone.
#[cfg(target_os = "macos")]
fn close_inherited_pipes() {
    let Ok(entries) = std::fs::read_dir("/dev/fd") else {
        return;
    };
    for entry in entries.flatten() {
        let Some(fd) = entry
            .file_name()
            .to_str()
            .and_then(|s| s.parse::<i32>().ok())
        else {
            continue;
        };
        if fd <= libc::STDERR_FILENO {
            continue;
        }
        // SAFETY: no other thread or Rust IO object owns an inherited pipe at entry.
        unsafe {
            let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
            if libc::fcntl(fd, libc::F_GETFD) == 0
                && libc::fstat(fd, stat.as_mut_ptr()) == 0
                && stat.assume_init().st_mode & libc::S_IFMT == libc::S_IFIFO
            {
                libc::close(fd);
            }
        }
    }
}

fn main() -> std::process::ExitCode {
    #[cfg(unix)]
    orochi::process::open_files();
    let args: Vec<_> = std::env::args_os().collect();
    #[cfg(target_os = "macos")]
    if args
        .get(1)
        .is_some_and(|a| a.as_encoded_bytes().starts_with(b"--internal-"))
    {
        close_inherited_pipes();
    }
    // What Orochi's own servers start below an agent (the browser, a simulator's helper) has a
    // lifetime of its own, so it does not carry the agent's mark.
    #[cfg(unix)]
    if args
        .get(1)
        .is_some_and(|a| a.as_encoded_bytes().starts_with(b"--internal-"))
        && args[1] != orochi::process::SUPERVISE_FLAG
    {
        // SAFETY: no other thread runs yet.
        unsafe { std::env::remove_var(orochi::process::LEASE) };
    }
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
        if args.get(1).is_some_and(|a| a == orochi::leftovers::FLAG) {
            return orochi::leftovers::serve(&args[2..]);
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
        if args.get(1).is_some_and(|a| a == "--internal-chrome") {
            return orochi::browser::chrome::serve(&args[2..]);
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
