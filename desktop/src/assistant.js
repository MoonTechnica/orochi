// The assistant's own pieces. An assistant is a conversation like any other — its channel, its
// members and their threads are the window's (`docs/resident-organization-design.md`) — so this
// file only holds what the conversation does not have: the card for a routine an agent proposed
// and the person allows, and the screen that makes the first assistant.
//
// A classic script like `routines.js`, inside a function so its names do not meet that file's
// in the page's one global scope; it reaches the window as `window.OrochiAssistant`.
(() => {
  const node = (tag, className, value) => {
    const n = document.createElement(tag);
    if (className) n.className = className;
    if (value !== undefined) n.textContent = value;
    return n;
  };
  const button = (label, onclick, className = "") => {
    const b = node("button", className, label);
    b.type = "button";
    b.addEventListener("click", onclick);
    return b;
  };

  /// A proposal in words: when it would run, or the command it would watch and how often.
  function proposalWords(r) {
    if (r.watch) {
      const secs = r.every_secs || 0;
      const every = secs >= 3600 && secs % 3600 === 0 ? `${secs / 3600}h` : `${Math.round(secs / 60)}m`;
      return { when: `every ${every}`, command: r.watch };
    }
    return { when: r.schedule || "", command: null };
  }

  const words = (text, lang) =>
    (typeof window !== "undefined" && window.OrochiRoutines?.scheduleWords?.(text, lang)) || text;

  function proposalCard(routine, ctx) {
    const { t, call } = ctx;
    const card = node("div", "as-proposal");
    card.dataset.routine = routine.id;
    const { when, command } = proposalWords(routine);
    card.append(node("h4", "", command ? t("Proposed watch") : t("Proposed routine")));
    card.append(node("div", "as-when", words(when, ctx.lang)));
    if (command) card.append(node("code", "as-command", command));
    if (routine.member) card.append(node("div", "as-by", t("Run by {name}").replace("{name}", routine.member)));
    card.append(node("p", "as-what", routine.instruction));
    card.append(
      node(
        "p",
        "as-note",
        command ? t("This command runs here with nobody present. The agent it wakes reads, and asks you before it changes anything.") : t("Nobody is there when it runs: it reads, and asks you before it changes anything."),
      ),
    );
    const row = node("div", "as-answer");
    const decide = (action) => async () => {
      for (const b of row.querySelectorAll?.("button") || []) b.disabled = true;
      const done = await call("routine_action", { id: routine.id, action });
      if (done === null) ctx.report?.(t("That did not work."));
      await ctx.refresh();
    };
    row.append(button(t("Don't allow"), decide("decline")), button(t("Allow"), decide("approve"), "primary"));
    card.append(row);
    return card;
  }

  /// No resident yet: it is turned on, and that is all. What it does is decided by the work,
  /// through the team it brings in, so nothing is asked up front — not even a name, which
  /// nobody calls it by. Turned on, its conversation opens and its lead greets the person.
  function drawStart(page, ctx) {
    const { t, call } = ctx;
    const box = node("div", "as-start");
    // Closed from where the title is, as every other dialog in the window is.
    const head = node("div", "as-start-head");
    head.append(node("h2", "", t("Your assistant")));
    if (ctx.close) head.append(button("×", () => ctx.close(), "as-close"));
    box.append(head);
    box.append(
      node(
        "p",
        "",
        t("Your assistant leads a team of agents: it brings in the members each job needs and lets them go when the job is done. Talk to it here; ask it to check something every morning and it proposes a routine for you to allow."),
      ),
    );
    const make = button(t("Turn on my assistant"), async () => {
      make.disabled = true;
      const made = await call("resident_add", { name: "assistant", instruction: "", language: ctx.lang });
      if (!made) {
        make.disabled = false;
        return ctx.report?.(t("The resident was not made."));
      }
      await call("ensure_host", { thread: made.thread });
      await ctx.openThread(made.thread);
    }, "primary");
    box.append(make);
    page.append(box);
  }

  const api = { proposalCard, proposalWords, drawStart };
  if (typeof window !== "undefined") window.OrochiAssistant = api;
  if (typeof module !== "undefined") module.exports = api;
})();
