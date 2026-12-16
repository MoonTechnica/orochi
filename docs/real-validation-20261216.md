# Real validation, 2026-12-16: agents drawing A2UI surfaces with `show`

What was run: the debug binary with its own data directory, a three-file Git repository, the
decision model off, one agent enabled at a time, through `orochi threads new` / `send` /
`host`. The request, in Japanese, asked to see the release progress in `TODO.md` "on screen",
with a way to choose the next item and to write a note. A press was composed by the clients'
own `a2ui.js` from the recorded surface and sent as the next message; a third message asked
for the same surface to be updated.

## What happened before the fixes

| Agent | Result |
| --- | --- |
| Claude (`claude-agent-acp`) | Drew the surface on the second call. The first was refused for `variant: "h2"`, which A2UI 1.0's Text does not have. The press and its data model were understood. |
| Codex (`codex-acp`, gpt-5.6-luna) | Ten refused calls and no surface. It wrote `component: {"type": "Column", …}`, `component: {"Column": {…}}` and `children: {"explicitList": […]}` — A2UI 0.8 and 0.9 — and the refusal said only that `root` had no `component`. It then made a page with another MCP server of its own. |
| Codex, later turn | Updating the surface was refused (the mailbox process was a new one), so it created a second and then a third surface under new ids. |
| Claude, another run | Wrote a web page, started a local server and opened the browser tool instead of calling `show`. |

## What changed

- `surface::earlier` reads the 0.8 and 0.9 spellings as what they mean.
- A refused component is told the shape to write, and the tool's input schema
  (`surface::schema`) names the catalog where a component's name goes; the description carries
  one whole example.
- Text takes `h1`–`h5` in Orochi's catalog.
- `createSurface` of a shown id replaces the surface, and an unknown surface's refusal says so.
- The prompt note says the chat is the screen the person means.

## What happened after

Both agents, same request, new conversations: a surface on the first `show` call, the press
answered with the chosen item and the note, and the third message replacing the surface under
the same `surfaceId` (Codex after one refused `updateDataModel`). Both surfaces were drawn by
the phone's web build from the recorded rows.

## Not measured

The desktop window and a real phone drawing these rows; Antigravity and OpenCode; a surface
with media, Tabs or a Modal written by a real agent; one request per agent is not a rate.
