//! Local management, before opening a workspace, starting a keeper or checking accounts.
use super::RosterCommand;
use crate::config::{Config, Paths};
use crate::policy::Registry;
use anyhow::{Context, Result};
use clap::Subcommand;
use serde::Serialize;
use serde_json::{Value, json};

#[derive(Debug, Subcommand)]
pub enum CatalogCommand {
    /// List entries and the IDs accepted by enable and disable.
    List,
    /// Turn on the named entry in the user configuration.
    Enable { id: String },
    /// Turn off the named entry without removing it.
    Disable { id: String },
}

#[derive(Serialize)]
struct Entry {
    id: String,
    enabled: bool,
    #[serde(flatten)]
    details: Value,
}

fn entries(config: &Config, paths: &Paths, profiles: bool) -> Vec<Entry> {
    if profiles {
        // Instructions and command lines can contain private material.
        return config.profiles.iter().map(|p| Entry {
            id: p.name.clone(),
            enabled: !p.disabled,
            details: json!({
                "agents": p.agents, "models": p.models, "languages": p.languages, "tasks": p.tasks,
                "complexities": p.complexities, "read_only": p.read_only, "prefer": p.prefer,
                "effort": p.effort, "reasoning": p.reasoning,
                "skills": p.skills, "mcp": p.mcp, "require_mcp": p.require_mcp,
                "system_prompt_chars": p.system_prompt.trim().chars().count(),
                "hooks": p.hooks.iter().map(|hook| hook.event).collect::<Vec<_>>(),
            }),
        }).collect();
    }
    let plugins = crate::plugins::all(&paths.data, &config.extensions);
    let skills = crate::skills::with_plugins(&paths.data, &config.extensions, &plugins);
    let mut rows: Vec<_> = plugins
        .into_iter()
        .map(|p| Entry {
            id: format!("plugin:{}", p.id),
            enabled: p.enabled,
            details: json!({"name": p.name, "origin": p.origin, "skills": p.skills.len(),
            "mcp": p.servers.iter().map(|s| &s.name).collect::<Vec<_>>(),
            "left_out": p.left_out}),
        })
        .collect();
    rows.extend(skills.into_iter().map(|s| Entry {
        id: s.id,
        enabled: s.enabled,
        details: json!({"name": s.name, "origin": s.origin, "kind": s.kind}),
    }));
    rows
}

pub(super) fn run(
    paths: &Paths,
    profiles: bool,
    command: Option<&CatalogCommand>,
    as_json: bool,
) -> Result<u8> {
    let config = Config::load(&paths.config)?;
    let mut rows = entries(&config, paths, profiles);
    let change = match command {
        Some(CatalogCommand::Enable { id }) => Some((id, true)),
        Some(CatalogCommand::Disable { id }) => Some((id, false)),
        _ => None,
    };
    if let Some((id, on)) = change {
        rows.retain(|entry| entry.id == *id);
        let entry = rows
            .first_mut()
            .with_context(|| format!("no such entry: {id}"))?;
        if entry.enabled != on {
            Config::edit(&paths.config, &config, |latest| {
                if profiles {
                    let profile = latest
                        .profiles
                        .iter_mut()
                        .find(|p| p.name == *id)
                        .context("profile changed while editing")?;
                    profile.disabled = !on;
                } else {
                    latest.extensions.set(id, on);
                }
                Ok(())
            })?;
            entry.enabled = on;
            if !as_json {
                eprintln!("Saved {}", paths.config.display());
            }
        }
    }
    if as_json {
        println!("{}", serde_json::to_string_pretty(&rows)?);
    } else {
        if rows.is_empty() {
            if profiles {
                println!(
                    "No profiles. Add [[profiles]] to {}",
                    paths.config.display()
                );
            } else {
                println!("No local skills or plugins found.");
            }
        }
        for entry in rows {
            let state = if entry.enabled { "on" } else { "off" };
            println!("{state:3}  {}", entry.id.escape_debug());
            if profiles {
                let details = entry.details.as_object().context("profile details")?;
                for (key, value) in details {
                    if value.is_null()
                        || value == 0
                        || (value == false && key == "prefer")
                        || (value.as_array().is_some_and(Vec::is_empty)
                            && !matches!(key.as_str(), "mcp" | "skills"))
                    {
                        continue;
                    }
                    println!("     {key} = {value}");
                }
            }
        }
    }
    Ok(0)
}

/// Manual roster management has no need for a repository, running routines or accounts.
pub(super) fn roster(paths: &Paths, command: &RosterCommand, json: bool) -> Result<u8> {
    let mut config = Config::load(&paths.config)?;
    match command {
        RosterCommand::Show => {
            let policies = Registry::load(&paths.data)?;
            let listing = crate::roster::listing(&config, &policies, &paths.data);
            if json {
                println!("{}", serde_json::to_string_pretty(&listing)?);
            } else {
                print_roster(&listing);
            }
        }
        RosterCommand::Set { agent, models, off } => {
            let before = config.clone();
            crate::roster::set(&mut config, agent, models, *off)?;
            crate::roster::save_changes(&paths.config, &before, &config)?;
            let entry = config.agents.iter().find(|a| a.id == *agent).unwrap();
            println!(
                "{agent}: {}{}",
                if entry.enabled { "" } else { "off; " },
                if entry.models.is_empty() {
                    "every model it advertises".to_owned()
                } else {
                    entry.models.join(", ")
                }
            );
            println!("wrote {}", paths.config.display());
        }
        RosterCommand::Note { agent, model, text } => {
            let before = config.clone();
            let text = text.join(" ");
            crate::roster::set_note(&mut config, agent, model, &text)?;
            crate::roster::save_changes(&paths.config, &before, &config)?;
            let entry = config.agents.iter().find(|a| a.id == *agent).unwrap();
            match entry.notes.get(model.trim()) {
                Some(note) => println!("{agent} {model}: {note}"),
                None => println!("{agent} {model}: no note"),
            }
            println!("wrote {}", paths.config.display());
        }
        RosterCommand::Suggest { .. } | RosterCommand::Research { .. } => unreachable!(),
    }
    Ok(0)
}

fn print_roster(listing: &crate::roster::Listing) {
    for agent in &listing.agents {
        let state = match (agent.enabled, agent.routing_only) {
            (false, _) => "off",
            (true, true) => "adviser",
            (true, false) => "on",
        };
        println!(
            "{:<16} {:<8} {}",
            agent.id,
            state,
            if agent.models.is_empty() {
                "every model it advertises".to_owned()
            } else {
                agent.models.join(", ")
            }
        );
        if !agent.installed {
            println!(
                "  ({}: `orochi setup --install {}`)",
                agent.status, agent.id
            );
        } else if agent.known.is_empty() {
            println!("  (not discovered here yet: `orochi agents --discover`)");
        }
        for model in &agent.known {
            println!(
                "  {} {:<40} {}",
                if model.chosen { "*" } else { " " },
                model.id,
                model.about
            );
            for (label, values) in [("reasoning", &model.reasoning), ("mode", &model.modes)] {
                if let Some(values) = values.as_ref().filter(|v| !v.is_empty()) {
                    println!("    {label} = {}", values.join(", ").escape_debug());
                }
            }
            if let Some(note) = &model.note {
                println!("    you said: {note}");
            }
        }
    }
}
