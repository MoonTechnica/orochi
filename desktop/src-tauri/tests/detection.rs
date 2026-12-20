//! A running desktop process must notice the CLI sidecar's registry updates.
#![cfg(unix)]

use orochi_desktop::view::{self, Client};
use std::{fs, os::unix::fs::PermissionsExt};

#[test]
fn a_window_can_find_sign_in_to_and_enable_new_clis_without_starting_an_agent() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path();
    let config = data.join("config.toml");
    let window = Client::open(data).unwrap().with_config(&config);
    let bin = data.join("toolchain/bin");
    fs::create_dir_all(&bin).unwrap();
    let install = |name: &str| {
        let path = bin.join(name);
        fs::write(&path, "#!/bin/sh\ntouch \"$0.launched\"\nexit 1\n").unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    install("cursor-agent");
    let found = view::detect_installed(data).unwrap().found;
    assert!(found.iter().any(|id| id == "cursor"));
    // A second installation is discovered by a different process.
    install("grok");
    orochi::harness::detect::local(data).unwrap();
    for (agent, cli) in [("cursor", "cursor-agent"), ("grok-build", "grok")] {
        let entry = || {
            window
                .roster()
                .unwrap()
                .agents
                .into_iter()
                .find(|a| a.id == agent)
                .unwrap()
        };
        assert!(entry().installed && !entry().enabled);
        let command =
            view::login_terminal_command(&bin.join("orochi"), &config, data, Some(agent)).unwrap();
        assert!(command.ends_with(&format!(" login -- {agent}")));
        window.set_roster(agent, &[], false).unwrap();
        assert!(entry().enabled);
        assert!(!bin.join(format!("{cli}.launched")).exists());
    }
    assert!(orochi::harness::detect::due(data));
}
