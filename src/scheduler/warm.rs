//! The lead's agent kept running between two messages of one conversation.
//!
//! Starting an agent for each message is most of what a person waits for: measured 2026-12-23
//! on Claude Code, a prompt to a session loaded in a new process answered in 9 to 10 s, and in
//! 27 s where an MCP server was slow to start, against 2 to 4 s in the process that had
//! answered before. So a turn that ended well leaves its agent idle, and the next one takes it
//! up only where it would have started the very same thing.
use crate::{
    acp::{Client, EventSink},
    config::{AgentConfig, McpServerConfig, PermissionMode},
    mailbox::Tier,
    router::mcp_intent::Restrictions,
};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// Everything a session is started with. Another value of any of it is another session.
#[derive(Clone, PartialEq)]
pub(crate) struct Terms {
    pub agent: AgentConfig,
    pub root: PathBuf,
    pub permission: PermissionMode,
    pub read_only: bool,
    pub model: Option<String>,
    pub peer: Option<String>,
    pub tier: Option<Tier>,
    pub limits: Restrictions,
    pub meta: Option<crate::discovery::Meta>,
}

pub(crate) struct Parked {
    client: Client,
    terms: Terms,
    servers: Vec<McpServerConfig>,
    since: Instant,
}

impl Parked {
    /// `client` is at rest (`Client::rest`).
    pub fn new(client: Client, terms: Terms, servers: Vec<McpServerConfig>) -> Self {
        Self {
            client,
            terms,
            servers,
            since: Instant::now(),
        }
    }

    pub fn expired(&self, keep: Duration) -> bool {
        self.since.elapsed() >= keep || self.client.disconnected()
    }

    /// The running agent, where it holds this session on these terms. Servers it has beyond
    /// the ones asked for are no difference: a request that names none leaves some out only to
    /// start fewer, and one that forbids any changes `limits`.
    pub fn adopt(
        mut self,
        session: &str,
        terms: &Terms,
        servers: &[McpServerConfig],
        events: Option<EventSink>,
    ) -> Option<Client> {
        // What this agent cannot take was left out when it started, too.
        let (_, unfit) = crate::mcp::attach_for(
            servers,
            self.client.capabilities.mcp,
            self.terms.agent.sandboxed,
        );
        let same = self.client.capabilities.session_id == session
            && self.terms == *terms
            && servers.iter().all(|server| {
                self.servers.contains(server) || unfit.iter().any(|(name, _)| *name == server.name)
            })
            && !self.client.disconnected();
        if !same {
            return None;
        }
        self.client.wake(events);
        Some(self.client)
    }
}

pub(crate) fn terms(
    agent: &AgentConfig,
    root: &Path,
    options: &super::RunOptions,
    limits: &Restrictions,
    meta: Option<crate::discovery::Meta>,
) -> Terms {
    Terms {
        agent: agent.clone(),
        root: root.to_path_buf(),
        permission: options.permission,
        read_only: options.read_only,
        model: options.overrides.model.clone(),
        peer: options.peer.clone(),
        tier: crate::mailbox::tier(options.peer.as_deref()),
        limits: limits.clone(),
        meta,
    }
}
