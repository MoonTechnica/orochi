//! Commands from the user's configuration only. No repository or plugin hook is imported.
use super::Plan;
use crate::{
    agents::{AgentError, ErrorKind},
    interrupt::Since,
    types::{ExecutionCandidate, TaskDescriptor},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{path::Path, process::Stdio, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const CONTEXT_BYTES: usize = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    BeforePrompt,
    AfterPrompt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hook {
    pub event: Event,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default = "timeout")]
    pub timeout_secs: u64,
    #[serde(default)]
    pub include_task: bool,
}

fn timeout() -> u64 {
    10
}

impl Hook {
    pub(super) fn validate(&self, profile: &str) -> Result<()> {
        let path = Path::new(&self.command);
        ensure!(
            !self.command.trim().is_empty()
                && !self.command.contains('\0')
                && !self.args.iter().any(|s| s.contains('\0'))
                && (path.is_absolute() || path.file_name() == Some(path.as_os_str())),
            "profile {profile} hook needs an absolute executable or a name on PATH"
        );
        ensure!(
            (1..=300).contains(&self.timeout_secs),
            "profile {profile} hook timeout_secs must be between 1 and 300"
        );
        Ok(())
    }

    async fn run(&self, root: &Path, mut input: Vec<u8>) -> Result<String> {
        let program = crate::discovery::locate(&self.command).context("executable not found")?;
        let capture = self.event == Event::BeforePrompt;
        let mut command = tokio::process::Command::new(program);
        command
            .args(&self.args)
            .current_dir(root)
            .envs(crate::pane::quiet_hooks())
            .stdin(Stdio::piped())
            .stdout(if capture {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stderr(Stdio::null())
            .kill_on_drop(true);
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn()?;
        let _guard = crate::evaluator::ProcessGuard(child.id());
        let mut stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take();
        input.push(b'\n');
        let write = async move {
            if let Err(error) = stdin.write_all(&input).await
                && error.kind() != std::io::ErrorKind::BrokenPipe
            {
                return Err(error.into());
            }
            Ok::<_, anyhow::Error>(())
        };
        let read = async move {
            let mut output = Vec::new();
            if let Some(stdout) = stdout {
                stdout
                    .take(CONTEXT_BYTES as u64 + 1)
                    .read_to_end(&mut output)
                    .await?;
                ensure!(
                    output.len() <= CONTEXT_BYTES,
                    "hook output exceeds {CONTEXT_BYTES} bytes"
                );
            }
            Ok::<_, anyhow::Error>(String::from_utf8(output)?)
        };
        let wait = async {
            let status = child.wait().await?;
            ensure!(status.success(), "hook exited with {status}");
            Ok::<_, anyhow::Error>(())
        };
        let (_, output, ()) = tokio::try_join!(write, read, wait)?;
        Ok(output)
    }
}

pub(crate) struct Invocation<'a> {
    pub root: &'a Path,
    pub candidate: &'a ExecutionCandidate,
    pub descriptor: &'a TaskDescriptor,
    pub task: &'a str,
    pub attempt: usize,
    pub resumed: bool,
    pub read_only: bool,
    pub sandboxed: bool,
    pub since: Since,
}

impl Invocation<'_> {
    async fn run(
        &self,
        profile: &str,
        hook: &Hook,
        result: Option<&Result<bool, AgentError>>,
    ) -> Result<String> {
        ensure!(
            !self.sandboxed,
            "host hooks are unavailable inside a sandbox"
        );
        let mut input = json!({
            "event": hook.event, "profile": profile, "attempt": self.attempt,
            "agent": self.candidate.agent, "model": self.candidate.model,
            "reasoning": self.candidate.reasoning_level, "mode": self.candidate.mode,
            "task_type": self.descriptor.task_type, "language": self.descriptor.language,
            "complexity": self.descriptor.complexity, "read_only": self.read_only,
            "resumed": self.resumed,
        });
        if hook.include_task {
            input["task"] = json!(self.task);
        }
        if let Some(result) = result {
            input["result"] = json!(match result {
                Ok(true) => "completed",
                Ok(false) => "unfinished",
                Err(error) => error.kind.key(),
            });
        }
        let future = hook.run(self.root, serde_json::to_vec(&input)?);
        tokio::select! {
            biased;
            _ = self.since.wait() => Err(AgentError::new(ErrorKind::Cancelled, "interrupted during hook").into()),
            result = tokio::time::timeout(Duration::from_secs(hook.timeout_secs), future) =>
                result.context("hook timed out")?,
        }
    }

    /// A before hook can stop dispatch. A local refusal must not train a model's
    /// failure rate or send the same request to a different agent.
    pub async fn before(&self, plan: &Plan<'_>) -> Result<String> {
        let mut context = String::new();
        let local = plan.preflight(self.root, self.sandboxed, self.read_only);
        if !local.is_empty() {
            context.push_str("\n\n");
            context.push_str(&local);
        }
        for (profile, hook) in plan.hooks().filter(|(_, h)| h.event == Event::BeforePrompt) {
            let output = self
                .run(profile, hook, None)
                .await
                .with_context(|| format!("profile {profile} before_prompt hook"))?;
            if !output.trim().is_empty() {
                context.push_str("\n\n");
                context.push_str(output.trim());
                ensure!(
                    context.trim().len() <= CONTEXT_BYTES,
                    "combined hook context exceeds {CONTEXT_BYTES} bytes"
                );
            }
        }
        Ok(context)
    }

    /// A notification failure must never cause a completed prompt to be rerun.
    pub async fn after(
        &self,
        plan: &Plan<'_>,
        result: &Result<bool, AgentError>,
        mut warn: impl FnMut(String),
    ) {
        for (profile, hook) in plan.hooks().filter(|(_, h)| h.event == Event::AfterPrompt) {
            if self.since.interrupted() {
                break;
            }
            if let Err(error) = self.run(profile, hook, Some(result)).await {
                warn(format!("profile {profile} after_prompt hook: {error:#}"));
            }
        }
    }
}
