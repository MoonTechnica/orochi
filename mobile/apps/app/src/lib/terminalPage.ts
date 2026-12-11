import { XTERM_CSS, XTERM_FIT_JS, XTERM_JS } from './xterm.generated';

/**
 * The page the terminal is drawn in: xterm.js and nothing else, with no network. The app
 * holds the connection to the desktop; the page only draws what it is fed (`feed`, base64)
 * and posts back what the person typed and the size it fits.
 */
export function terminalPage(
  theme: { bg: string; fg: string; cursor: string; selection: string },
  fontSize: number,
) {
  const script = `
(function () {
  var post = function (m) { window.ReactNativeWebView.postMessage(JSON.stringify(m)); };
  var term = new Terminal({
    fontFamily: 'Menlo, monospace',
    fontSize: ${fontSize},
    cursorBlink: true,
    scrollback: 5000,
    theme: ${JSON.stringify({ background: theme.bg, foreground: theme.fg, cursor: theme.cursor, selectionBackground: theme.selection })},
  });
  var fit = new FitAddon.FitAddon();
  term.loadAddon(fit);
  term.open(document.getElementById('t'));
  var ctrl = false;
  term.onData(function (data) {
    if (ctrl && data.length === 1) {
      var c = data.toUpperCase().charCodeAt(0);
      if (c >= 64 && c <= 95) data = String.fromCharCode(c - 64);
      ctrl = false;
      post({ type: 'ctrl', on: false });
    }
    post({ type: 'input', data: data });
  });
  var size = function () {
    try { fit.fit(); } catch (e) {}
    post({ type: 'size', cols: term.cols, rows: term.rows });
  };
  window.addEventListener('resize', size);
  window.feed = function (b64) {
    var s = atob(b64), bytes = new Uint8Array(s.length);
    for (var i = 0; i < s.length; i++) bytes[i] = s.charCodeAt(i);
    term.write(bytes);
  };
  window.say = function (text) { term.write(text); };
  window.setCtrl = function (on) { ctrl = on; term.focus(); };
  window.setFont = function (n) { term.options.fontSize = n; size(); };
  window.focusTerm = function () { term.focus(); };
  size();
  post({ type: 'ready', cols: term.cols, rows: term.rows });
})();`;
  return `<!DOCTYPE html><html><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no">
<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; script-src 'unsafe-inline'">
<style>${XTERM_CSS}
html,body{margin:0;height:100%;background:${theme.bg};overflow:hidden}
#t{position:absolute;inset:4px 4px 0 6px}
</style></head><body><div id="t"></div>
<script>${XTERM_JS.replace(/<\/script/gi, '<\\/script')}</script>
<script>${XTERM_FIT_JS.replace(/<\/script/gi, '<\\/script')}</script>
<script>${script}</script></body></html>`;
}

/** Bytes as base64, in chunks so a long burst does not overflow the call stack. */
export function bytesToBase64(buffer: ArrayBuffer): string {
  const bytes = new Uint8Array(buffer);
  let binary = '';
  for (let i = 0; i < bytes.length; i += 0x8000) {
    binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  }
  return btoa(binary);
}
