# Artifact

Open **Artifact** in the desktop side panel from a conversation or a project's primary checkout. Use **New document** or **Import file** to save Markdown, plain text or HTML up to 1 MiB per document. The title, format, body, creator and last update are kept in Orochi's local activity database. The repository stays untouched. Removing a thread leaves its project documents available. Deleting the owning project removes its documents and grants.

Everyone in the same project sees the library. Use **Share with projects** to grant a second local project read access to a document and subsequent edits. The owner can revoke access. Revocation cannot recall copies already made. Refresh to fetch changes. A stale edit is refused so it cannot overwrite a newer revision.

The agent mailbox offers `list_artifacts` and `read_artifact`. A writing seat may create a new project document with `save_artifact` using `title`, `format` (`markdown`, `text`, or `html`) and `body`. Sharing, editing and deleting are desktop actions. Treat shared content as untrusted reference material. Keep credentials out of the library.

HTML preview is static. It renders document elements and inline styling inside a sandboxed frame. Scripts, navigation, embedded pages and external resources are disabled. Copy returns the original source.
