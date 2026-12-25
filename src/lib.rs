pub mod acp;
pub mod activity;
pub mod agents;
pub mod benchmark;
mod brain;
pub mod browser;
pub mod chat;
pub mod cli;
pub mod collaboration;
pub mod config;
pub mod context;
pub mod decision;
pub mod discovery;
pub mod effort;
#[cfg(unix)]
pub mod emulator;
pub mod evaluator;
pub mod extend;
pub mod gateway;
pub mod github;
pub mod harness;
pub mod interrupt;
pub mod keeper;
pub mod learning;
#[cfg(unix)]
pub mod leftovers;
pub mod login;
pub mod mailbox;
pub mod mcp;
pub mod media;
pub mod memory;
pub mod merge;
pub mod notify;
pub mod org;
pub mod pane;
pub mod places;
pub mod plugins;
pub mod policy;
pub mod prepared;
#[cfg(unix)]
pub mod process;
pub mod profiles;
#[cfg(unix)]
pub mod simulator;
/// Off Unix nothing is supervised, but the mailbox and the activity store still record who owns
/// a peer or a host. Without a start time a reused pid cannot be told apart, so an owner is
/// taken to be alive.
#[cfg(not(unix))]
pub mod process {
    /// Read by the supervisor, which only Unix has.
    pub const LAUNCH_DIR: &str = "OROCHI_LAUNCH_DIR";
    pub fn owner_identity() -> anyhow::Result<(i64, i64)> {
        Ok((i64::from(std::process::id()), 0))
    }

    pub fn owner_alive(_pid: i64, _start: i64) -> bool {
        true
    }
}
pub mod projects;
pub mod quota_sources;
pub mod reclaim;
pub mod research;
pub mod resident;
pub mod resources;
#[cfg(target_os = "macos")]
mod returning;
pub mod roster;
pub mod router;
pub mod routines;
pub mod sandbox;
pub mod scheduler;
pub mod setup;
pub mod skills;
pub mod storage;
pub mod surface;
pub mod types;
pub mod versions;

pub mod workspaces;
pub mod worktrees;

#[cfg(target_os = "macos")]
#[global_allocator]
static ALLOCATOR: returning::Returning = returning::Returning;
