//! A routine offline consistency check and an opt-in audit of public ACP
//! metadata. Neither starts a CLI or sends a model prompt.
use orochi::harness::{self, Set, detect, registry};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

#[test]
fn the_offline_catalog_lists_each_reviewed_launch_and_registry_id_once() {
    let catalog = detect::catalog();
    let mut local = BTreeSet::new();
    let mut commands = BTreeSet::new();
    let mut ids = BTreeSet::new();
    for row in &catalog {
        assert!(local.insert(&row.id), "duplicate {}", row.id);
        assert!(row.docs.starts_with("https://"), "{}", row.id);
        assert!(row.matches(&row.name.to_uppercase()));
        if let Some(setup) = &row.setup {
            assert!(!setup.trim().is_empty());
            assert!(row.registry_ids.is_empty());
            assert!(row.command.contains('<') || row.args.iter().any(|arg| arg.contains('<')));
            continue;
        }
        for cmd in std::iter::once(&row.command)
            .chain(&row.alternate_commands)
            .chain(row.variants.iter().map(|v| &v.command))
        {
            assert!(commands.insert(cmd), "ambiguous executable: {cmd}");
            assert!(row.matches(cmd));
        }
        for id in &row.registry_ids {
            assert!(ids.insert(id), "duplicate registry id: {id}");
            assert_eq!(registry::local_id(id), row.id);
            assert!(row.matches(id));
        }
    }
    for query in ["muse", "kimi-code", "opencode-v2", "claude-acp", "hermes"] {
        assert!(catalog.iter().any(|row| row.matches(query)), "{query}");
    }
    assert!(!catalog.iter().any(|row| row.matches("perplexity")));
    for name in [
        "perplexity",
        "pplx",
        "agent",
        "cmd",
        "python",
        "node",
        "docker",
        "mcode",
    ] {
        assert!(!commands.iter().any(|cmd| cmd.as_str() == name), "{name}");
    }
}

#[test]
fn catalog_does_not_require_a_working_profile_or_write_to_the_data_directory() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("broken.toml");
    let data = dir.path().join("unused");
    std::fs::write(&config, "[[invalid").unwrap();
    let run = |args: &[&str]| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_orochi"))
            .current_dir(dir.path())
            .env("OROCHI_CONFIG", &config)
            .env("OROCHI_DATA_DIR", &data)
            .env("OROCHI_ACP_REGISTRY", "must-not-be-read")
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!data.exists());
        output.stdout
    };
    let rows: Value =
        serde_json::from_slice(&run(&["--json", "agents", "catalog", "  MuSe AcP  "])).unwrap();
    assert_eq!(rows.as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["id"], "muse-code");
    let text = String::from_utf8(run(&["agents", "catalog", "opencode-v2"])).unwrap();
    assert!(text.contains("opencode acp"));
    assert_eq!(text.lines().count(), 1);
    assert!(run(&["agents", "catalog", "perplexity"]).is_empty());
}

#[test]
fn npm_launchers_match_the_reviewed_command_even_with_several_package_binaries() {
    let published = |id: &str, spec: &str| -> registry::Entry {
        serde_json::from_value(serde_json::json!({
            "id": id, "version": "1.0.0", "distribution": {"npx": {"package": spec}}
        }))
        .unwrap()
    };
    let kilo = published("kilo", "@kilocode/cli@7.8.32");
    let bins = serde_json::json!({"kilo": "bin/kilo", "kilocode": "bin/kilo", "cli": "bin/other"});
    assert_eq!(kilo.npm_command(&bins).unwrap(), "kilo");
    assert_eq!(
        kilo.npm_command(&serde_json::json!({"kilocode":"bin/kilo"}))
            .unwrap(),
        "kilocode"
    );
    for invalid in [
        serde_json::json!({"cli":"bin/other"}),
        serde_json::json!({"kilo":""}),
        Value::Null,
    ] {
        assert!(kilo.npm_command(&invalid).is_err());
    }
    let kimi = published("kimi-code", "@moonshot-ai/kimi-code@2.10.1");
    assert_eq!(
        kimi.npm_command(&serde_json::json!({"kimi":"dist/main.mjs"}))
            .unwrap(),
        "kimi"
    );
    let unknown = published("new-agent", "@org/new@1.2.3");
    assert_eq!(
        unknown
            .npm_command(&serde_json::json!({"new-acp":"bin/start"}))
            .unwrap(),
        "new-acp"
    );
    assert!(unknown.npm_command(&bins).is_err());
}

#[tokio::test]
#[ignore = "Reads the public ACP registry and npm package metadata, or supplied JSON snapshots"]
async fn audit_registry() {
    let entries: Vec<registry::Entry> = match std::env::var_os("OROCHI_REGISTRY_SNAPSHOT") {
        Some(path) => {
            let value: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            serde_json::from_value(value["agents"].clone()).unwrap()
        }
        None => registry::fetch().await.unwrap(),
    };
    let catalog = detect::catalog();
    let by_id: BTreeMap<_, _> = catalog
        .iter()
        .flat_map(|row| row.registry_ids.iter().map(move |id| (id.as_str(), row)))
        .collect();
    let published: BTreeSet<_> = entries.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(published.len(), entries.len(), "duplicate published id");
    let reviewed: BTreeSet<_> = by_id.keys().copied().collect();
    assert_eq!(
        published
            .symmetric_difference(&reviewed)
            .collect::<Vec<_>>(),
        Vec::<&&str>::new(),
        "registry IDs changed, review their upstream launch commands"
    );
    let bundled = Set::bundled();
    // Include binary names for the *other* supported platforms, too. A
    // macOS build should catch a changed Linux or Windows wrapper name.
    let reviewed_commands: Vec<Value> =
        serde_json::from_str(include_str!("../harnesses/acp-commands.json")).unwrap();
    let snapshots: Option<Value> = std::env::var_os("OROCHI_NPM_BINS_SNAPSHOT")
        .map(|path| serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap());
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(40))
        .build()
        .unwrap();
    let mut manifest_count = 0;
    let mut platform_count = 0;
    let mut ways = BTreeMap::new();
    for entry in &entries {
        let id = &entry.id;
        let row = by_id[id.as_str()];
        let metadata = reviewed_commands.iter().find(|c| c["id"] == row.id);
        if let Some(published) = metadata.filter(|c| c["id"] == *id) {
            assert_eq!(
                published["version"], entry.version,
                "{id}: review the new release"
            );
        }
        let way = entry.way();
        *ways
            .entry(match way {
                registry::Way::BuiltIn(_) => "built in",
                registry::Way::ByHand(_) => "manual",
                registry::Way::Npm => "npm",
                registry::Way::Python => "wheel",
                registry::Way::Archive => "archive",
            })
            .or_insert(0usize) += 1;
        if !matches!(way, registry::Way::BuiltIn(_) | registry::Way::ByHand(_)) {
            let h = registry::describe(entry, None).unwrap_or_else(|e| panic!("{id}: {e:#}"));
            assert_eq!(h.args, row.args, "{id}: install vs. detection");
        }
        let env = match bundled.get(&row.id) {
            Some(h) => h.env.clone(),
            None => {
                let found = detect::find(entry, &|cmd| cmd == row.command).unwrap();
                assert_eq!(found.args, row.args, "{id}: online vs. offline");
                found.env
            }
        };
        let distribution = &entry.distribution;
        if let Some(npx) = &distribution.npx {
            let (package, version) = npx.package.rsplit_once('@').unwrap();
            let bins = match &snapshots {
                Some(bins) => bins[id].clone(),
                None => {
                    let mut url = reqwest::Url::parse("https://registry.npmjs.org/").unwrap();
                    url.path_segments_mut().unwrap().push(package).push(version);
                    let body = client
                        .get(url)
                        .send()
                        .await
                        .unwrap()
                        .error_for_status()
                        .unwrap()
                        .bytes()
                        .await
                        .unwrap();
                    let manifest: Value = serde_json::from_slice(&body).unwrap();
                    assert_eq!(manifest["name"], package);
                    assert_eq!(manifest["version"], version);
                    manifest["bin"].clone()
                }
            };
            assert_eq!(
                entry.npm_command(&bins).unwrap(),
                row.command,
                "{id}: npm executable"
            );
            for cmd in std::iter::once(&row.command)
                .chain(&row.alternate_commands)
                .chain(row.variants.iter().map(|v| &v.command))
            {
                // An archive can publish a platform-specific executable
                // alongside a portable npm wrapper (e.g. siGit on Linux).
                let platform_alias = cmd != &row.command
                    && harness::platform()
                        .and_then(|p| distribution.binary.get(&p))
                        .is_some_and(|binary| {
                            let binary = binary.cmd.rsplit(['/', '\\']).next().unwrap();
                            binary.strip_suffix(".exe").unwrap_or(binary) == cmd
                        });
                assert!(
                    bins.get(cmd).is_some()
                        || platform_alias
                        || (bins.is_string() && package.rsplit('/').next() == Some(cmd.as_str())),
                    "{id}: missing npm command {cmd}"
                );
            }
            manifest_count += 1;
        }
        // Standalone Antigravity uses its own agy bridge, not the registry's
        // packaged distribution. It must not be silently switched to another CLI.
        if id == "antigravity-acp" {
            assert_eq!(row.command, "agy_acp_server.par");
            continue;
        }
        let launches = distribution
            .binary
            .values()
            .map(|b| (&b.args, &b.env))
            .chain(
                distribution
                    .npx
                    .iter()
                    .chain(&distribution.uvx)
                    .map(|p| (&p.args, &p.env)),
            );
        for (args, vars) in launches {
            let mut expected_args = args.clone();
            let mut expected_env = vars.clone();
            match id.as_str() {
                "sigit" if args.is_empty() => expected_args.push("--acp".into()),
                "github-copilot-cli" if args.as_slice() == ["--acp"] => {
                    expected_args.push("--stdio".into())
                }
                "fast-agent" => {
                    expected_env.remove("FAST_AGENT_MODEL");
                }
                "muse-code" => {
                    expected_env.remove("MUSE_EXPERIMENTAL_ACP");
                }
                _ => {}
            }
            assert_eq!(row.args, expected_args, "{id}: published arguments");
            assert_eq!(env, expected_env, "{id}: published environment");
        }
        for (platform, binary) in &distribution.binary {
            let cmd = binary.cmd.rsplit(['/', '\\']).next().unwrap();
            let cmd = cmd
                .strip_suffix(".exe")
                .or_else(|| cmd.strip_suffix(".cmd"))
                .unwrap_or(cmd);
            let alias = metadata.map_or_else(
                || row.alternate_commands.iter().any(|c| c == cmd),
                |local| {
                    local["platform_commands"][platform] == cmd
                        || local["alternate_commands"]
                            .as_array()
                            .is_some_and(|names| names.iter().any(|name| name == cmd))
                },
            );
            assert!(row.command == cmd || alias, "{id} on {platform}: {cmd}");
            platform_count += 1;
        }
    }
    println!(
        "{} registry IDs, {} reviewed local commands, {manifest_count} npm manifests, {platform_count} platform commands. {ways:?}",
        entries.len(),
        catalog.len()
    );
}

fn manual() -> BTreeMap<&'static str, &'static str> {
    serde_json::from_str(include_str!("../harnesses/acp-directory.json")).unwrap()
}

#[test]
fn every_reviewed_manual_entry_has_a_distinct_launch_or_a_setup_template() {
    let catalog = detect::catalog();
    let directory = manual();
    let mut covered = BTreeSet::new();
    for (name, id) in directory {
        assert!(covered.insert(id), "{name} duplicates {id}");
        let row = catalog
            .iter()
            .find(|r| r.id == id)
            .unwrap_or_else(|| panic!("missing {name}"));
        assert!(!row.command.is_empty());
        assert_eq!(row.directory_name.as_deref(), Some(name));
        assert!(row.matches(name), "{name}");
        if !row.registry_ids.is_empty() {
            assert!(row.setup.is_none());
        }
    }
    for row in &catalog {
        assert_eq!(
            covered.contains(row.id.as_str()),
            row.directory_name.is_some()
        );
    }
    assert!(covered.contains("muse-spark-code") && !covered.contains("muse-code"));
}

#[tokio::test]
#[ignore = "Reads the public ACP manual setup directory, or a supplied MDX snapshot"]
async fn audit_manual_directory() {
    let mdx = match std::env::var_os("OROCHI_ACP_DIRECTORY_SNAPSHOT") {
        Some(path) => std::fs::read_to_string(path).unwrap(),
        None => reqwest::Client::builder().timeout(std::time::Duration::from_secs(30))
            .build().unwrap()
            .get("https://raw.githubusercontent.com/agentclientprotocol/agent-client-protocol/main/docs/get-started/agents.mdx")
            .send().await.unwrap().error_for_status().unwrap().text().await.unwrap(),
    };
    let mut published = BTreeSet::new();
    for row in mdx
        .lines()
        .skip_while(|line| !line.contains("Command or setup instructions"))
        .skip(2)
        .take_while(|line| line.starts_with('|'))
    {
        let name = row.split('|').nth(1).unwrap().trim();
        let name = name
            .strip_prefix('[')
            .and_then(|link| link.split_once("]("))
            .map_or(name, |(label, _)| label);
        assert!(published.insert(name), "duplicate {name}");
    }
    let reviewed = manual().into_keys().collect::<BTreeSet<_>>();
    assert_eq!(
        published
            .symmetric_difference(&reviewed)
            .collect::<Vec<_>>(),
        Vec::<&&str>::new(),
        "review the changes to the ACP manual setup directory"
    );
    println!("{} manual setup entries mapped", published.len());
}
