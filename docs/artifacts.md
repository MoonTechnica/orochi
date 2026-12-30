# Artifact

Open **Artifact** in the desktop side panel from a conversation or a project's primary checkout, or open **Work → Artifact** in the mobile app. Use **New document** or **Import file** to save Markdown, plain text or HTML up to 1 MiB per document. The title, format, body, creator and last update are kept in Orochi's local activity database. The repository stays untouched. Removing a thread leaves its project documents available. Deleting the owning project removes its documents and grants.

Everyone in the same project sees the library. Use **Share with projects** to grant a second local project read access to a document and subsequent edits. The owner can revoke access. Revocation cannot recall copies already made. Refresh to fetch changes. A stale edit is refused so it cannot overwrite a newer revision.

The agent mailbox offers `list_artifacts` and `read_artifact`. A writing seat can create a document with `save_artifact` or add to a project-owned document with `append_artifact` using the revision from `read_artifact`. The user can share, edit and delete saved documents from either app. Treat shared content as untrusted reference material. Keep credentials out of the library.

HTML preview is static. It renders document elements and inline styling inside a sandboxed frame. Scripts, navigation, embedded pages and external resources are disabled. Copy returns the original source.

Agents use Artifact for research findings, verification reports, decisions and handoffs worth revisiting. Before starting related work, they look for existing documents. They can append new evidence or findings to a project-owned document on the same topic, create one for a new topic, and tell you its title in chat. Existing decisions from older work plans are imported once as editable documents.

Orochi keeps one document itself in each project where a team has worked, **How this team works**: how the team divides and hands over work, what its members asked of an assignment, what each role learned and how its work went. It is written again whenever the team learns something, so an edit there is replaced. To change how the team works, say so in the conversation.
