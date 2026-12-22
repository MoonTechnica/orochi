//! Built-in context is selected locally. Only these constants may reach the
//! adapter's system metadata. File contents and task text never go there.
use super::Plan;
use crate::types::TaskDescriptor;
use std::path::Path;

pub(super) fn guidance(task: &TaskDescriptor, read_only: bool) -> Option<&'static str> {
    match task.task_type.as_str() {
        "review" if read_only => Some(
            "Review without editing. Lead with reproducible defects, locations and consequences. Distinguish findings from untested risks.",
        ),
        "review" => Some(
            "Prioritize reproducible defects. Give file locations, consequences and a way to verify each finding.",
        ),
        "investigation" if read_only => Some(
            "Investigate without editing. Separate observed evidence from hypotheses and give the smallest discriminating check.",
        ),
        _ if read_only => Some(
            "Inspect without changing files or external state. Cite the evidence and identify what remains unverified.",
        ),
        "small_edit" => {
            Some("Keep this edit local. Check the resulting diff for unintended changes.")
        }
        "documentation" => Some(
            "Check names, commands and examples against the project. Flag any steps you could not verify.",
        ),
        "bug_fix" => Some(
            "Reproduce the symptom, fix its cause, then run a focused regression check. Preserve unrelated edits.",
        ),
        "test" => Some(
            "Exercise observable behavior, including failure and boundary cases. Report which checks ran and which failed.",
        ),
        "investigation" | "analysis" => Some(
            "Separate observations from hypotheses. Identify supporting evidence and the next check that would resolve uncertainty.",
        ),
        "architecture" | "planning" => Some(
            "Trace dependencies and constraints. State the tradeoffs, validation steps and any migration or rollback needs.",
        ),
        "refactor" | "migration" => Some(
            "Identify behavior and compatibility to preserve. Work in verifiable steps and check the changed boundaries.",
        ),
        "implementation" if task.language != "unknown" || task.framework.is_some() => Some(
            "Follow project conventions. Preserve unrelated changes and check the user-visible behavior, including failure paths. Report any unverified steps.",
        ),
        _ => None,
    }
}

impl Plan<'_> {
    /// These are passive checks, never commands taken from a checkout. They are
    /// separate from the user's executable hooks and never request new trust.
    pub(super) fn automatic_hooks(
        &self,
        root: &Path,
        sandboxed: bool,
        read_only: bool,
    ) -> Vec<&'static str> {
        if !self.adaptive.hooks || sandboxed {
            return vec![];
        }
        let mut names = Vec::new();
        if root.join(".envrc").is_file() {
            names.push("direnv");
        }
        if !read_only
            && matches!(
                self.task.task_type.as_str(),
                "implementation" | "bug_fix" | "test" | "refactor" | "migration"
            )
        {
            if root.join("scripts/check.sh").is_file() {
                names.push("project_checks");
            }
            if self.task.tests_available {
                names.push("verification_evidence");
            }
        }
        names
    }

    pub(super) fn preflight(&self, root: &Path, sandboxed: bool, read_only: bool) -> String {
        let mut lines = Vec::new();
        for name in self.automatic_hooks(root, sandboxed, read_only) {
            match name {
                "direnv" => lines.push("This checkout has .envrc. If tools are missing, use direnv exec . only with existing approval. Do not grant trust."),
                "project_checks" => lines.push("Check the project instructions for scripts/check.sh before verification. Inspect its effects and protect existing artifacts."),
                "verification_evidence" => lines.push("Record the check and result. A diff check alone is not a functional test."),
                _ => {}
            }
        }
        lines.join("\n")
    }
}
