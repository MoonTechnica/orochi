// The window's editor: CodeMirror 6 and its languages as one script, since the page has no
// bundler and no CDN. It sets `window.OrochiCode`; everything the page needs of the editor
// goes through that, so the page never names a CodeMirror class.
import { EditorState, Compartment } from "@codemirror/state";
import {
  EditorView, keymap, lineNumbers, highlightActiveLine, highlightActiveLineGutter, drawSelection,
  highlightSpecialChars, rectangularSelection, crosshairCursor, dropCursor,
} from "@codemirror/view";
import { defaultKeymap, history, historyKeymap, indentWithTab } from "@codemirror/commands";
import { searchKeymap, highlightSelectionMatches, search, openSearchPanel, gotoLine } from "@codemirror/search";
import {
  syntaxHighlighting, indentOnInput, bracketMatching, foldGutter, foldKeymap, LanguageDescription, indentUnit,
} from "@codemirror/language";
import { closeBrackets, closeBracketsKeymap } from "@codemirror/autocomplete";
import { languages } from "@codemirror/language-data";
import { classHighlighter, highlightCode } from "@lezer/highlight";
import { MergeView, unifiedMergeView } from "@codemirror/merge";

// Colours are the page's own variables, so light and dark follow the page with no second theme.
const look = EditorView.theme({
  "&": { color: "var(--text)", backgroundColor: "transparent", height: "100%", fontSize: "var(--code-size, 12.5px)" },
  ".cm-scroller": { fontFamily: "var(--mono)", lineHeight: "1.55", overflow: "auto" },
  ".cm-content": { caretColor: "var(--text)", padding: "8px 0" },
  ".cm-cursor, .cm-dropCursor": { borderLeftColor: "var(--text)" },
  "&.cm-focused": { outline: "none" },
  "&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection":
    { backgroundColor: "var(--select)" },
  ".cm-gutters": { backgroundColor: "transparent", color: "var(--muted)", border: "none" },
  ".cm-lineNumbers .cm-gutterElement": { padding: "0 10px 0 14px", minWidth: "36px", opacity: ".7" },
  ".cm-activeLine": { backgroundColor: "var(--line-here)" },
  ".cm-activeLineGutter": { backgroundColor: "transparent", color: "var(--text)", opacity: "1" },
  ".cm-foldPlaceholder": { backgroundColor: "var(--raised)", border: "none", color: "var(--muted)", padding: "0 6px" },
  ".cm-selectionMatch": { backgroundColor: "var(--match)" },
  ".cm-searchMatch": { backgroundColor: "var(--match)", outline: "1px solid var(--line)" },
  ".cm-searchMatch.cm-searchMatch-selected": { backgroundColor: "var(--match-here)" },
  ".cm-matchingBracket, &.cm-focused .cm-matchingBracket": { backgroundColor: "var(--match)", outline: "none" },
  ".cm-panels": { backgroundColor: "var(--panel)", color: "var(--text)", borderColor: "var(--line)" },
  ".cm-panels.cm-panels-top": { borderBottom: "1px solid var(--line)" },
  ".cm-panels.cm-panels-bottom": { borderTop: "1px solid var(--line)" },
  ".cm-panel.cm-search": { padding: "6px 10px", display: "flex", flexWrap: "wrap", gap: "6px", alignItems: "center" },
  ".cm-panel.cm-search label": { display: "inline-flex", alignItems: "center", gap: "4px", fontSize: "12px", color: "var(--muted)" },
  ".cm-panel.cm-search [name=close]": { position: "absolute", right: "8px", top: "4px", color: "var(--muted)", border: "none", background: "none", fontSize: "16px", cursor: "pointer" },
  ".cm-textfield": { backgroundColor: "var(--bg)", color: "var(--text)", border: "1px solid var(--line)", borderRadius: "6px", padding: "3px 8px", fontSize: "12px" },
  ".cm-button": { backgroundImage: "none", backgroundColor: "transparent", color: "var(--text)", border: "1px solid var(--line)", borderRadius: "6px", padding: "3px 8px", fontSize: "12px" },
  ".cm-tooltip": { backgroundColor: "var(--panel)", color: "var(--text)", border: "1px solid var(--line)", borderRadius: "8px" },
  ".cm-changedLine": { backgroundColor: "var(--diff-add-line) !important" },
  ".cm-deletedChunk": { backgroundColor: "var(--diff-del-line)", paddingLeft: "6px" },
  ".cm-changedText": { background: "var(--diff-add-text) !important" },
  ".cm-deletedChunk .cm-deletedText, .cm-deletedText": { background: "var(--diff-del-text) !important" },
  "&.cm-merge-a .cm-changedLine": { backgroundColor: "var(--diff-del-line) !important" },
  "&.cm-merge-a .cm-changedText": { background: "var(--diff-del-text) !important" },
  ".cm-changeGutter": { width: "3px", paddingLeft: "0" },
  ".cm-changedLineGutter": { backgroundColor: "var(--diff-add)" },
  ".cm-deletedLineGutter": { backgroundColor: "var(--diff-del)" },
  "&.cm-merge-a .cm-changedLineGutter": { backgroundColor: "var(--diff-del)" },
  ".cm-collapsedLines": { backgroundColor: "var(--raised)", backgroundImage: "none", color: "var(--muted)", padding: "3px 14px", fontSize: "11px" },
});

/// The language a path or a fence's word names, if it is one of the bundled ones.
function describe(name) {
  if (!name) return null;
  const file = String(name).split(/[\\/]/).pop();
  return LanguageDescription.matchFilename(languages, file)
    || LanguageDescription.matchLanguageName(languages, String(name), true)
    || null;
}

async function support(name) {
  const found = describe(name);
  if (!found) return null;
  try {
    return await found.load();
  } catch {
    return null;
  }
}

function base(language, { wrap = false } = {}) {
  return [
    lineNumbers(),
    highlightActiveLineGutter(),
    highlightSpecialChars(),
    history(),
    foldGutter({ openText: "⌄", closedText: "›" }),
    drawSelection(),
    dropCursor(),
    EditorState.allowMultipleSelections.of(true),
    indentOnInput(),
    syntaxHighlighting(classHighlighter),
    bracketMatching(),
    closeBrackets(),
    rectangularSelection(),
    crosshairCursor(),
    highlightActiveLine(),
    highlightSelectionMatches(),
    search({ top: true }),
    indentUnit.of("  "),
    look,
    language.of([]),
    wrap ? EditorView.lineWrapping : [],
  ];
}

/// An editor in `parent`. `save(text)` is Cmd-S; `change(dirty)` is told when the text first
/// differs from what was last loaded or saved, and when it matches again.
function editor(parent, { doc = "", path = "", readOnly = false, wrap = false, save = null, change = null, line = null } = {}) {
  const language = new Compartment();
  const locked = new Compartment();
  let clean = doc;
  let dirty = false;
  const tell = (now) => {
    if (now === dirty) return;
    dirty = now;
    change?.(dirty);
  };
  const view = new EditorView({
    parent,
    state: EditorState.create({
      doc,
      extensions: [
        base(language, { wrap }),
        locked.of([EditorState.readOnly.of(readOnly), EditorView.editable.of(!readOnly)]),
        keymap.of([
          { key: "Mod-s", preventDefault: true, run: () => { save?.(view.state.doc.toString()); return true; } },
          ...closeBracketsKeymap, ...defaultKeymap, ...searchKeymap, ...historyKeymap, ...foldKeymap, indentWithTab,
        ]),
        EditorView.updateListener.of((update) => {
          if (update.docChanged) tell(update.state.doc.length !== clean.length || update.state.doc.toString() !== clean);
        }),
      ],
    }),
  });
  support(path).then((found) => {
    if (found && !view.destroyedByPage) view.dispatch({ effects: language.reconfigure(found) });
  });
  const reveal = (n) => {
    const total = view.state.doc.lines;
    const at = view.state.doc.line(Math.max(1, Math.min(total, Number(n) || 1)));
    view.dispatch({ selection: { anchor: at.from }, effects: EditorView.scrollIntoView(at.from, { y: "center" }) });
  };
  if (line) reveal(line);
  return {
    view,
    get value() { return view.state.doc.toString(); },
    get dirty() { return dirty; },
    /// What is on disk now: the text is replaced and counts as clean.
    load(text) {
      clean = text;
      view.dispatch({ changes: { from: 0, to: view.state.doc.length, insert: text } });
      tell(false);
    },
    /// What was just written is what is on disk.
    saved(text = view.state.doc.toString()) {
      clean = text;
      tell(view.state.doc.toString() !== clean);
    },
    lock(on) {
      view.dispatch({ effects: locked.reconfigure([EditorState.readOnly.of(on), EditorView.editable.of(!on)]) });
    },
    reveal,
    find() { openSearchPanel(view); },
    goto() { gotoLine(view); },
    focus() { view.focus(); },
    destroy() { view.destroyedByPage = true; view.destroy(); },
  };
}

/// Two versions of one file. Side by side, or as one column with what was removed shown
/// in place; unchanged stretches fold away.
function diff(parent, { before = "", after = "", path = "", split = true } = {}) {
  const collapse = { margin: 3, minSize: 6 };
  const shared = (language) => [
    base(language),
    EditorState.readOnly.of(true),
    EditorView.editable.of(false),
    keymap.of([...defaultKeymap, ...searchKeymap, ...foldKeymap]),
  ];
  if (split) {
    const la = new Compartment();
    const lb = new Compartment();
    const view = new MergeView({
      parent,
      a: { doc: before, extensions: shared(la) },
      b: { doc: after, extensions: shared(lb) },
      collapseUnchanged: collapse,
      gutter: true,
    });
    support(path).then((found) => {
      if (!found) return;
      view.a.dispatch({ effects: la.reconfigure(found) });
      view.b.dispatch({ effects: lb.reconfigure(found) });
    });
    return { destroy() { view.destroy(); } };
  }
  const language = new Compartment();
  const view = new EditorView({
    parent,
    state: EditorState.create({
      doc: after,
      extensions: [
        shared(language),
        unifiedMergeView({ original: before, mergeControls: false, collapseUnchanged: collapse, gutter: true }),
      ],
    }),
  });
  support(path).then((found) => found && view.dispatch({ effects: language.reconfigure(found) }));
  return { destroy() { view.destroy(); } };
}

/// `code` as runs of `[text, classes]`, for text that is shown and not edited: a fenced block
/// in a message, a line of a patch. `null` where the language is not one of the bundled ones.
async function highlight(code, name) {
  const found = await support(name);
  if (!found) return null;
  const runs = [];
  const tree = found.language.parser.parse(code);
  highlightCode(code, tree, classHighlighter, (text, classes) => runs.push([text, classes || ""]), () => runs.push(["\n", ""]));
  return runs;
}

window.OrochiCode = { editor, diff, highlight, known: (name) => Boolean(describe(name)) };
