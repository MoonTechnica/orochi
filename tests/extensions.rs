//! Skills and plugins Orochi gives every agent, whichever CLI it is.
use orochi::config::{Config, ExtensionsConfig};
use orochi::{plugins, skills};
use std::path::Path;

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn skill(dir: &Path, name: &str, description: &str) {
    write(
        &dir.join(name).join("SKILL.md"),
        &format!("---\nname: {name}\ndescription: {description}\n---\n\n# {name}\nDo it well.\n"),
    );
}

/// A plugin in Claude Code's shape, with a skill, a command, an MCP server, and the parts only
/// Claude Code can use.
fn make_plugin(root: &Path, name: &str) {
    write(
        &root.join(".claude-plugin/plugin.json"),
        &format!(r#"{{"name": "{name}", "version": "1.2.0", "description": "Makes things"}}"#),
    );
    skill(
        &root.join("skills"),
        &format!("{name}-design"),
        "Design a thing",
    );
    write(
        &root.join("commands/check.md"),
        "---\ndescription: Run the checks\n---\nRun `make check` and say what failed.\n",
    );
    write(
        &root.join(".mcp.json"),
        r#"{"mcpServers": {"kit": {"command": "/bin/sh", "args": ["${CLAUDE_PLUGIN_ROOT}/kit.sh", "${PLUGIN_ROOT}/x"]}}}"#,
    );
    write(&root.join("agents/critic.md"), "---\nname: critic\n---\n");
    write(&root.join("hooks/hooks.json"), "{}");
}

#[test]
fn front_matter_reads_plain_quoted_and_folded_values() {
    let pairs = skills::front_matter(
        "---\nname: \"a-skill\"\ndescription: >\n  Use it when\n  things break.\nother: 'x'\n---\nbody\n",
    );
    assert_eq!(
        pairs,
        vec![
            ("name".into(), "a-skill".into()),
            ("description".into(), "Use it when things break.".into()),
            ("other".into(), "x".into()),
        ]
    );
    assert!(skills::front_matter("no front matter").is_empty());
}

#[test]
fn skills_come_from_orochi_its_plugins_and_this_machines_clis_first_of_a_name_winning() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let home = dir.path().join("home");
    skill(&skills::dir(&data), "review", "Orochi's review");
    skill(
        &home.join(".claude/skills"),
        "review",
        "Claude's review, shadowed",
    );
    skill(&home.join(".claude/skills/synced"), "deploy", "Deploy it");
    skill(&home.join(".codex/skills"), "poster", "Make a poster");
    skill(
        &home.join(".config/muse/skills"),
        "sketch",
        "Sketch a design",
    );
    skill(&home.join(".agents/skills"), "browse", "Use the browser");
    make_plugin(&plugins::dir(&data).join("kit"), "kit");

    let config = ExtensionsConfig::default();
    let found = skills::all_from(&data, &config, Some(&home));
    let names: Vec<(&str, &str)> = found
        .iter()
        .map(|s| (s.name.as_str(), s.origin.as_str()))
        .collect();
    assert_eq!(
        names,
        vec![
            ("review", "orochi"),
            ("kit-design", "plugin:orochi/kit"),
            ("kit:check", "plugin:orochi/kit"),
            ("deploy", "claude"),
            ("poster", "codex"),
            ("sketch", "muse-code"),
            ("browse", "agents"),
        ]
    );
    assert_eq!(found[0].description, "Orochi's review");
    assert_eq!(
        found[2].description, "Run the checks",
        "a command is offered as a skill"
    );

    // Turned off, a skill is listed but not given; without the machine's, only Orochi's own.
    let mut config = ExtensionsConfig::default();
    config.set("skill:codex/poster", false);
    let active = skills::active_from(&data, &config, Some(&home));
    assert!(!active.iter().any(|s| s.name == "poster"));
    config.machine = false;
    let own = skills::active_from(&data, &config, Some(&home));
    assert_eq!(
        own.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["review", "kit-design", "kit:check"]
    );
}

#[test]
fn a_fresh_session_is_told_each_skill_and_where_its_file_is_within_a_bound() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    for i in 0..40 {
        skill(
            &skills::dir(&data),
            &format!("skill-{i:02}"),
            &"x".repeat(300),
        );
    }
    let mut config = ExtensionsConfig {
        machine: false,
        ..ExtensionsConfig::default()
    };
    let note = skills::note_from(&data, &config, None).unwrap();
    assert!(note.starts_with("Skills:"));
    assert!(note.len() <= config.note_chars + 64, "{}", note.len());
    assert!(
        note.contains(
            &skills::dir(&data)
                .join("skill-00/SKILL.md")
                .display()
                .to_string()
        )
    );
    assert!(note.contains("more not listed for length"));
    assert!(note.contains("…"), "a long description is cut");
    config.disabled = (0..40)
        .map(|i| format!("skill:orochi/skill-{i:02}"))
        .collect();
    assert_eq!(
        skills::note_from(&data, &config, None),
        None,
        "nothing to say, nothing said"
    );
}

#[test]
fn a_plugin_gives_its_skills_commands_and_servers_and_names_what_only_one_cli_can_use() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("kit");
    make_plugin(&root, "kit");
    let read = plugins::read(&root, "orochi/kit", "orochi");
    assert_eq!(read.name, "kit");
    assert_eq!(read.version, "1.2.0");
    assert_eq!(
        read.skills
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["kit-design", "kit:check"]
    );
    assert_eq!(read.servers.len(), 1);
    let root_text = root.display().to_string();
    assert_eq!(
        read.servers[0].args,
        [format!("{root_text}/kit.sh"), format!("{root_text}/x")],
        "both spellings of the plugin's folder are filled in"
    );
    assert_eq!(read.left_out, ["1 agent", "hooks"]);

    // The manifest may name its MCP file and skill folders, but nothing outside the plugin.
    let other = dir.path().join("other");
    write(
        &other.join("plugin.json"),
        r#"{"name": "other", "mcpServers": "./servers.json", "skills": ["./more", "../kit/skills"]}"#,
    );
    write(
        &other.join("servers.json"),
        r#"{"mcpServers": {"docs": {"type": "http", "url": "https://docs.example/mcp"}}}"#,
    );
    skill(&other.join("more"), "extra", "An extra one");
    let read = plugins::read(&other, "orochi/other", "orochi");
    assert_eq!(read.servers[0].url, "https://docs.example/mcp");
    assert_eq!(
        read.skills
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["extra"]
    );
}

#[test]
fn claude_codes_plugins_installed_for_the_user_and_left_on_are_used_where_they_are() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let home = dir.path().join("home");
    let cache = home.join(".claude/plugins/cache");
    for name in ["on", "off", "project"] {
        make_plugin(&cache.join(name), name);
    }
    write(
        &home.join(".claude/plugins/installed_plugins.json"),
        &serde_json::json!({"version": 2, "plugins": {
            "on@market": [{"scope": "user", "installPath": cache.join("on")}],
            "off@market": [{"scope": "user", "installPath": cache.join("off")}],
            "project@market": [{"scope": "project", "projectPath": "/p", "installPath": cache.join("project")}],
            "gone@market": [{"scope": "user", "installPath": cache.join("gone")}],
        }})
        .to_string(),
    );
    write(
        &home.join(".claude/settings.json"),
        r#"{"enabledPlugins": {"on@market": true, "off@market": false}}"#,
    );
    let mut config = Config::default();
    let found = plugins::all_from(&data, &config.extensions, Some(&home));
    assert_eq!(
        found.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(),
        ["on@market"]
    );
    assert_eq!(found[0].origin, "claude");

    // Its servers join every session's, and go when the plugin is turned off.
    plugins::apply_from(&mut config, &data, Some(&home));
    assert_eq!(config.mcp.plugins.len(), 1);
    assert_eq!(config.mcp.plugins[0].0, "on@market");
    let (servers, _) = orochi::mcp::servers(&config.mcp, dir.path(), &Default::default());
    assert_eq!(
        servers.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["kit"]
    );
    config.extensions.set("plugin:on@market", false);
    plugins::apply_from(&mut config, &data, Some(&home));
    assert!(config.mcp.plugins.is_empty());
}

#[test]
fn a_plugin_installs_from_a_folder_or_a_marketplace_and_one_of_orochis_can_be_removed() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let source = dir.path().join("src-kit");
    make_plugin(&source, "kit");
    let outcome = plugins::install(&data, source.to_str().unwrap(), None).unwrap();
    assert_eq!(
        serde_json::to_value(&outcome).unwrap()["plugin"]["servers"],
        serde_json::json!([{"name": "kit"}])
    );
    let plugins::Outcome::Installed { plugin } = outcome else {
        panic!("a plugin folder installs at once");
    };
    assert_eq!(plugin.id, "orochi/kit");
    assert!(
        plugins::dir(&data)
            .join("kit/skills/kit-design/SKILL.md")
            .is_file()
    );
    // A copy: the original going does not take it.
    std::fs::remove_dir_all(&source).unwrap();
    let config = ExtensionsConfig {
        machine: false,
        ..Default::default()
    };
    assert_eq!(plugins::all_from(&data, &config, None).len(), 1);

    // A marketplace lists what it offers, then installs the one chosen.
    let market = dir.path().join("market");
    make_plugin(&market.join("plugins/alpha"), "alpha");
    make_plugin(&market.join("plugins/beta"), "beta");
    write(
        &market.join(".claude-plugin/marketplace.json"),
        r#"{"name": "m", "plugins": [
            {"name": "alpha", "source": "./plugins/alpha", "description": "First"},
            {"name": "beta", "source": "./plugins/beta"},
            {"name": "escape", "source": "../../etc"}
        ]}"#,
    );
    let outcome = plugins::install(&data, market.to_str().unwrap(), None).unwrap();
    let plugins::Outcome::Choose { offers } = outcome else {
        panic!("a marketplace of several asks which");
    };
    assert_eq!(
        offers.iter().map(|o| o.name.as_str()).collect::<Vec<_>>(),
        ["alpha", "beta", "escape"]
    );
    let outcome = plugins::install(&data, market.to_str().unwrap(), Some("beta")).unwrap();
    assert!(matches!(outcome, plugins::Outcome::Installed { plugin } if plugin.name == "beta"));
    assert!(
        plugins::install(&data, market.to_str().unwrap(), Some("escape")).is_err(),
        "a plugin outside its marketplace is refused"
    );

    // From a Git address, as `git clone` fetches it.
    let repo = dir.path().join("repo");
    make_plugin(&repo, "gamma");
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@t",
                    "-c",
                    "commit.gpgsign=false"
                ])
                .args(args)
                .current_dir(&repo)
                .output()
                .unwrap()
                .status
                .success()
        )
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "gamma"]);
    let url = format!("file://{}", repo.display());
    let outcome = plugins::install(&data, &url, None).unwrap();
    assert!(matches!(outcome, plugins::Outcome::Installed { plugin } if plugin.name == "gamma"));
    assert!(!plugins::dir(&data).join("gamma/.git").exists());

    plugins::remove(&data, "beta").unwrap();
    assert!(!plugins::dir(&data).join("beta").exists());
    assert!(plugins::remove(&data, "../data").is_err());
    let names: Vec<_> = plugins::all_from(&data, &config, None)
        .into_iter()
        .map(|p| p.name)
        .collect();
    assert_eq!(names, ["gamma", "kit"], "staging folders are never listed");
}

#[test]
fn orochis_own_skills_are_added_written_and_removed_but_nobody_elses() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let source = dir.path().join("mine");
    skill(&source, "release", "Cut a release");
    write(&source.join("release/notes.md"), "extra");
    let added = skills::add(&data, &source.join("release")).unwrap();
    assert_eq!(added.name, "release");
    assert!(skills::dir(&data).join("release/notes.md").is_file());
    assert!(
        skills::add(&data, &source.join("release")).is_err(),
        "one of a name"
    );

    let written = skills::create(
        &data,
        "triage",
        "Sort new issues: by label",
        "1. Read.\n2. Label.",
    )
    .unwrap();
    assert_eq!(written.description, "Sort new issues: by label");
    assert!(skills::create(&data, "../x", "d", "b").is_err());
    skills::remove(&data, "triage").unwrap();
    assert!(skills::remove(&data, "triage").is_err());
}

#[cfg(unix)]
#[test]
fn extension_imports_are_staged_and_copy_only_internal_acyclic_links() {
    use std::os::unix::fs::symlink;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    let source = dir.path().join("src");
    skill(&source, "local", "local helper");
    let local = source.join("local");
    symlink(".", local.join("loop")).unwrap();
    assert!(skills::add(&data, &local).is_err());
    assert!(!skills::dir(&data).join("local").exists());
    std::fs::remove_file(local.join("loop")).unwrap();
    symlink("SKILL.md", local.join("copy.md")).unwrap();
    let installed = skills::add(&data, &local).unwrap();
    let copied = installed.path.with_file_name("copy.md");
    assert!(copied.is_file() && !copied.is_symlink());

    let plugin = source.join("kit");
    make_plugin(&plugin, "kit");
    plugins::install(&data, plugin.to_str().unwrap(), None).unwrap();
    let path = plugins::dir(&data).join("kit");
    let old = std::fs::read(path.join("skills/kit-design/SKILL.md")).unwrap();
    skill(&plugin.join("skills"), "kit-design", "new version");
    write(&source.join("outside"), "external file");
    symlink("../outside", plugin.join("unrelated")).unwrap();
    assert!(plugins::install(&data, plugin.to_str().unwrap(), None).is_err());
    assert_eq!(
        std::fs::read(path.join("skills/kit-design/SKILL.md")).unwrap(),
        old
    );
    assert!(!path.join("unrelated").exists());
    std::fs::remove_file(plugin.join("unrelated")).unwrap();
    plugins::install(&data, plugin.to_str().unwrap(), None).unwrap();
    assert_ne!(
        std::fs::read(path.join("skills/kit-design/SKILL.md")).unwrap(),
        old
    );
}
