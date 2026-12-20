//! The sign-in coordinator needs a real terminal owned by the user. No
//! credentials, keystrokes or terminal output pass through the webview.
use std::process::Command;

#[cfg(windows)]
pub fn open(mut login: Command) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    // The sidecar is a console executable, the parent is a GUI application.
    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
    login.creation_flags(CREATE_NEW_CONSOLE).spawn()?;
    Ok(())
}

#[cfg(not(windows))]
fn terminals(login: &Command) -> impl Iterator<Item = Command> {
    // Use each terminal's argv form. Never join these into a shell command.
    [
        ("/usr/bin/xdg-terminal-exec", "--"),
        ("/usr/bin/x-terminal-emulator", "-e"),
        ("/usr/bin/gnome-terminal", "--"),
        ("/usr/bin/kgx", "--"),
        ("/usr/bin/konsole", "-e"),
        ("/usr/bin/xfce4-terminal", "-x"),
        ("/usr/bin/alacritty", "-e"),
        ("/usr/bin/xterm", "-e"),
    ]
    .into_iter()
    .map(|(program, separator)| {
        let mut terminal = Command::new(program);
        terminal
            .arg(separator)
            .arg(login.get_program())
            .args(login.get_args());
        terminal
    })
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn open(login: Command) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    for mut terminal in terminals(&login) {
        match terminal.spawn() {
            Ok(mut child) => {
                std::thread::spawn(move || {
                    let _ = child.wait();
                });
                return Ok(());
            }
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        }
    }
    Err(Error::new(
        ErrorKind::NotFound,
        "No supported terminal found. Run orochi login in your terminal.",
    ))
}

#[cfg(all(test, not(windows)))]
#[test]
fn desktop_terminals_receive_the_sidecar_and_each_argument_verbatim() {
    let mut login = Command::new("/opt/Orochi App/orochi");
    login.args([
        "--config",
        "/home/a b/it's $(ignored).toml",
        "--data-dir",
        "/a;b",
        "login",
        "--",
        "cursor",
        "grok",
    ]);
    let mut count = 0;
    for terminal in terminals(&login) {
        let mut args = terminal.get_args();
        let flag = args.next().unwrap();
        assert!(matches!(flag.to_str(), Some("--" | "-e" | "-x")));
        assert_eq!(args.next(), Some(login.get_program()));
        assert!(args.eq(login.get_args()));
        count += 1;
    }
    assert!(count > 0);
}
