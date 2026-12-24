# One desktop opening another (design, 2026-12-24)

Read and drive the conversations of another computer's Orochi from this one, over Tailscale: open
a Mac Studio's conversations on a MacBook, send, answer, stop. The work goes on running where it
was; nothing is copied or synchronized. Spreading one request over several computers is **not**
this, and is not built.

## Shape

```
window "Mac Studio — Orochi"  ──peer_call──▶  peers.rs (this computer)
                                                 │  HTTP + WebSocket over the tailnet
                                                 ▼
                              remote.rs (the other computer: the phone's door, unchanged)
```

- **The other side is the phone's server** (`docs/mobile-remote-design.md`): the same switch, the
  same single-use code, the same whitelist, the same list of paired devices. Nothing was added to
  it, so a computer that already lets a phone in can be opened as it is.
- **`desktop/src-tauri/src/peers.rs`** is the client. It keeps the paired computers in
  `<data>/remote/peers.json` (0600; this file holds the bearer tokens, which the client side has
  to have), makes the requests, and holds one `/events` socket per open window. The page names a
  computer by a key and never sees a token.
- **Each computer opens in a window of its own** (label `peer-<key>`). The page is the same
  `app.js`, told whose it is by `window.OROCHI_PEER` before it runs. Swapping the contents of the
  main window instead would have dropped its terminals, its unsaved edits and its notifications.
- **`invoke` is the one seam in the page.** In a peer window every command goes to `peer_call`;
  `HERE` are this computer's own, and `NOT_ASKED` is what the window asks by itself and the other
  side does not offer, answered with nothing. A new command the page polls for belongs in one of
  the two or on the server's whitelist.

- **The project list of the main window has every computer's checkouts.** A project here and one
  there are the same where their GitHub repository is (`owner/name`, never the folder's name): they
  are one heading, and the other computer's checkout is a card under it with that computer's name
  as a badge. A project that is only there is listed after this computer's. Nothing is synchronized:
  a card is that computer's folder, branch and conversations. Choosing a conversation opens it in
  that computer's window; *New thread on …* makes one there, in the place that project uses. The
  main window reads the others while it can be seen, at most every two seconds and only when
  something moved; one that went away keeps its rows, dimmed.
- **The Office of the main window shows one computer at a time.** Once another computer is added,
  its header names each of them, with how many conversations wait for the person there; a computer
  that cannot be reached is marked and says why. A room of another one opens in that computer's window, at that
  conversation. Each window has a link of its own (`Peers::changed` takes the window), since what
  moved is told once.

## Using it

Both computers are on and signed in to Tailscale as the same person.

1. On the computer to open, once: Settings → Other computers, turn on *Let my other computers find
   this one and ask to connect*.
2. On this one: Settings → Other computers lists it. Press *Connect*; six digits appear.
3. The other computer shows a question with the same digits. *Approve* lets this one in, *Decline*
   (and Esc) does not. Nobody answering in three minutes ends the request.
4. The name beside *Orochi* at the top of the sidebar chooses the computer.

For a computer signed in to Tailscale with another account, *Connect with a link instead* on the
same page makes a link on the one and takes it on the other (valid five minutes, once).

## Security

- **Asking without a link** (`POST /join` in `remote.rs`) is off until it is turned on. Who is asking
  is Tailscale's answer about the connection's address (`tailscale whois`, `tailnet.rs`), never what
  the request says: another person's computer, one shared into the tailnet and a tagged one are
  refused before anybody is asked. Tailscale only decides who may ask. The token is given out after
  the person approves, and only to the asker, which fetches it with a secret of its own.
- One computer asks at a time, so the digits on the screen are not replaced while they are read, and
  an answer names the request it was for. Giving up, or turning the setting off, takes the question away.
- A page in a browser cannot ask: a request with `Origin` or `Sec-Fetch-Site`, or whose `Host` is a
  name rather than an address, is refused.
- Any program on another computer of the same person can ask. That is what the approval is for.
- The link is plain HTTP and relies on Tailscale for encryption, so an address outside
  100.64.0.0/10 is refused before anything is sent. No proxy is used and no redirect followed:
  either would hand the token to another party.
- A name instead of an address is refused, and so is this computer's own link.
- Settings, sign-in, setup, deleting a conversation or a project, and opening local programs are
  not on the whitelist. The window leaves them out of its menus, and `peers.rs` refuses them.
- A web link in a conversation over there opens in this computer's browser: `http` and `https` only,
  and only on a click. An address on `localhost` is the other computer's and is not opened.
- *Remove* also signs this computer out over there. Where the other one cannot be reached, it is
  removed here and the page says that it is still listed there.

## What works in a peer window

Built: the project and conversation list, the Office, Activity and Search, conversations with
their members, plan and work, pictures and recordings, sending with files (chosen, dropped or
pasted, up to 8 MB each, sent to the other computer first), answering questions, stopping,
levels, new conversations in a project that is already there, renaming, pinning and archiving
conversations, and reading files and changes. Notifications from a peer window carry the
computer's name, and come only while that window is open.

Not built yet:

- **A LAN without Tailscale.** It needs TLS with the other side's certificate pinned at pairing,
  and finding computers on the network.
- Editing files, committing, the terminal, and the browser and simulator tabs of the other computer.
  Files open for reading there, and what cannot be done from here is not offered. A sandbox that
  does not exist yet is made on that computer.
- Adding a project over there from here.

## Known limits

- The person has to be able to see the other computer's screen to approve (in front of it, or by
  screen sharing), with its Orochi window open: a server started at login alone has nobody to ask.
  A phone cannot approve.
- A repository that is not on GitHub is not recognised as the same one, and two clones of one
  repository on this computer take the other computer's checkout under the first of them.
- Activity and Search in the main window list this computer's conversations only.
- A computer that came up on another port than 47821 (that port was taken), or whose Tailscale
  address changed, has to be paired again.
- The window reads the whole conversation (gzipped) each time it moves, one read at a time and at
  least 0.7 s apart; the phone's incremental `conversation` leaves out fields the window draws. The
  cost on a long conversation over a slow link is **not measured**.

## Status (2026-12-24)

- **Automated:** `desktop/src-tauri/tests/peers.rs` runs `peers.rs` against the real `remote.rs` on
  loopback (pairing, pairing again, revoking, sending with a file, the change feed, pictures with
  `Range`, what is refused, and asking, approving,
  declining and giving up with a stand-in `tailscale`); `desktop/tests/ui.test.mjs` drives the page of a peer window
  and the Office with another computer in it.
- **Run by hand on one Mac over loopback**, a debug window against `orochi-remote --demo-data`: the
  peer window opened, listed the demo conversations, drew pictures and a recording, and sent a message
  that the other side's host took up, while the main window stayed on its own data.
- **Looked at in a browser** with made-up answers: the Office switched between computers, the
  project list with the same repository on two of them, one that
  cannot be reached, a narrow window, and a peer window opened at a conversation.
- **Not verified:** asking and approving between two real computers, the Office's switch in the real window, two real computers, a real tailnet, a computer that sleeps while its window is
  open, Windows and Linux.
