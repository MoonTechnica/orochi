// The window. It holds no truth of its own: every screen below is a query, and the four
// things it changes — a queued turn, an answer, a control, what has been seen — are rows the
// core acts on. Polling is `changed()`, which names the threads something happened in, so a
// quiet second costs one small query rather than a re-read of the conversation.
const native = window.__TAURI__.core.invoke;

// Another computer's window (docs/desktop-remote-design.md): the same page, told before it runs
// whose it is. Everything it asks goes to that computer through `peer_call`; what is this
// computer's own (a notification, the list of computers) stays here, and what the window asks by
// itself and the other side does not offer is answered with nothing rather than an error.
const PEER = window.OROCHI_PEER || null;
const HERE = new Set(["notify", "peers", "peer_open", "peer_upload", "open_web", "fetch_picture"]);
const NOT_ASKED = {
  badge: null, touch_active: null, update_check: null, setup_status: null, pending_logins: [],
  reconcile_login: null, refresh_quota: null, tree_refresh: null, browser_status: null,
  simulator_devices: [], scm_changes: null, desktop_work_notifications: null,
};
/// What `peers.rs` says of another computer carries its name, so it is matched, not looked up.
const PEER_SAYS = [
  [/^(.+) cannot be reached\. Check that .*$/, "{name} cannot be reached. Check that it is awake, on Tailscale, and lets devices connect."],
  [/^(.+) did not answer in time\. Check that .*$/, "{name} did not answer in time. Check that it is awake, on Tailscale, and lets devices connect."],
  [/^The link to (.+) was lost\. Trying again\.$/, "The link to {name} was lost. Trying again."],
  [/^(.+) runs an older Orochi that cannot do this$/, "{name} runs an older Orochi that cannot do this"],
];
function peerSaid(error) {
  const said = String(error).replace(/^Error: /, "");
  for (const [pattern, words] of PEER_SAYS) {
    const name = pattern.exec(said)?.[1];
    if (name) return t(words).replace("{name}", () => t(name));
  }
  return t(said);
}
/// The conversations read last, with the point of the store's feed each was read at: the next
/// read brings only the rows that changed since. A few are kept, since a long one is large.
/// Drops the oldest of what a list kept for as long as the window is open.
const capped = (kept, most) => {
  for (const old of kept.keys()) {
    if (kept.size <= most) break;
    kept.delete(old);
  }
};
const heldThreads = new Map();
const HELD_THREADS = 3;
/// A long conversation opens at its newest turns, as many as hold this many rows: one of forty
/// thousand rows took over a second to read and was 48 MB to be handed, at every opening. The
/// turns before are read as they are scrolled to (`readEarlier`), or all at once by what has
/// to look through all of it (`readWhole`).
const TAIL_ROWS = 400;
async function readThread(id) {
  const held = heldThreads.get(id);
  // The part held, named at every later reading so that the count is of that part.
  const part = held?.from == null ? {} : { from: held.from, ...(held.fromSeq == null ? {} : { fromSeq: held.fromSeq }) };
  let fresh = await call("thread", held ? { id, since: held.cursor, ...part } : { id, tail: TAIL_ROWS });
  if (fresh && fresh.base !== null && fresh.base !== undefined) {
    const items = held && fresh.base === held.cursor ? mergeRows(held.thread.items, fresh.items) : [];
    // A row was taken away, or the answer is to another question: read whole.
    fresh = items.length === fresh.count ? { ...fresh, items } : await call("thread", { id, ...part });
  }
  if (!fresh) {
    heldThreads.delete(id);
    return fresh;
  }
  // Another computer, or an older one, answers whole and without a cursor.
  if (fresh.cursor === undefined || (heldThreads.get(id)?.cursor ?? 0) > fresh.cursor) return fresh;
  heldThreads.delete(id);
  heldThreads.set(id, { cursor: fresh.cursor, thread: fresh, from: fresh.from ?? null, fromSeq: fresh.from_seq ?? null });
  for (const old of heldThreads.keys()) {
    if (heldThreads.size <= HELD_THREADS) break;
    heldThreads.delete(old);
  }
  return fresh;
}
/// The turns before the ones held, `rows` of them or with `null` all there are. `true` where
/// some came, for the conversation to be drawn again.
const earlierReads = new Map();
function readEarlier(id, rows = TAIL_ROWS) {
  const held = heldThreads.get(id);
  if (!held || held.from == null) return Promise.resolve(false);
  if (earlierReads.has(id)) return earlierReads.get(id);
  const read = (async () => {
    // A turn far larger than a page is held from one of its rows on: the rows ahead of it come first.
    const before = { id, before: held.from, ...(held.fromSeq == null ? {} : { beforeSeq: held.fromSeq }) };
    const more = await call("thread", rows == null ? before : { ...before, tail: rows });
    if (!more || heldThreads.get(id) !== held) return false;
    const from = more.from ?? null;
    held.from = from;
    held.fromSeq = more.from_seq ?? null;
    held.thread = { ...held.thread, items: mergeRows(more.items, held.thread.items), from: from ?? undefined, earlier: from != null };
    return true;
  })().finally(() => earlierReads.delete(id));
  earlierReads.set(id, read);
  return read;
}
/// All of a conversation, for what looks through every turn of it: a member's thread, a place
/// someone was sent to that is not among the turns held.
async function readWhole(id) {
  await earlierReads.get(id);
  await readEarlier(id, null);
  return heldThreads.get(id)?.thread ?? null;
}
/// Both are in the order of `seq`; a changed row takes the place of the one held.
function mergeRows(held, changed) {
  if (!changed.length) return held;
  const rows = new Map(changed.map((item) => [item.seq, item]));
  const merged = held.map((item) => {
    const now = rows.get(item.seq);
    rows.delete(item.seq);
    return now || item;
  });
  if (!rows.size) return merged;
  const last = merged.at(-1)?.seq ?? -1;
  merged.push(...rows.values());
  return changed.some((item) => rows.has(item.seq) && item.seq < last) ? merged.sort((a, b) => a.seq - b.seq) : merged;
}

const NOT_REMOTE = "That can only be done on the computer itself.";
async function peerInvoke(name, args) {
  if (HERE.has(name)) return native(name, args);
  if (name in NOT_ASKED) return NOT_ASKED[name];
  if (name === "changed") {
    const moved = await native("peer_changed", { key: PEER.key });
    peerLink(moved);
    return moved.all ? [state.thread, ...moved.threads] : moved.threads;
  }
  try {
    return await native("peer_call", { key: PEER.key, command: name, args: args || {} });
  } catch (error) {
    throw peerSaid(error);
  }
}
const invoke = PEER ? peerInvoke : native;

const el = (id) => document.getElementById(id);
const call = async (name, args) => {
  try {
    return await invoke(name, args);
  } catch (error) {
    report(String(error));
    return null;
  }
};
/// Whether a command that answers nothing was carried out: its answer is null either way, so
/// `call` cannot tell a refusal from a success.
const did = async (name, args) => {
  try {
    await invoke(name, args);
    return true;
  } catch (error) {
    report(String(error));
    return false;
  }
};

const state = {
  // The settings page that is open, or null while the conversation is in its place.
  settings: null,
  mobilePage: false,
  // The office overview is the window's home: it holds the main area until a conversation is chosen.
  office: true,
  officeSig: "",
  // Who has just arrived, is leaving, or has left; rooms that are wrapping up or closing. Each
  // lasts for a moment, so the office changes the way a place does rather than between frames.
  officeLast: null,
  officeWrap: new Map(),
  officeLeaving: new Map(),
  officeHidden: new Set(),
  officeNew: new Map(),
  officeUntil: 0,
  thread: null,
  projects: [],
  navigationProjects: [],
  residents: [],
  prompts: [],
  folders: [],
  open: new Set(JSON.parse(localStorage.getItem("open") || "[]")),
  file: null,
  // Which of Agents / Insights / Settings is open over the conversation, if any. The
  // conversation is the window; these are asked for and dismissed.
  panel: null,
  scope: "turn",
  comments: [],
  // Every seat still working, across threads, and the accounts: the status bar and the rows
  // under each thread read these.
  live: [],
  agents: [],
  agentsAt: 0,
  agentsBusy: false,
  // Done threads the Activity screen was told to put away, until they change again. A viewer's
  // convenience, so it lives in this window's storage and nowhere else.
  cleared: new Map(remembered("cleared")),
  unreadOnly: false,
  // What each conversation was at the last look, and which questions were already open: a
  // notification is a change, and the first look sees none.
  // Conversations opened or closed by hand in the list, to show the agents inside them.
  expanded: new Map(),
  statuses: null,
  asked: new Set(),
  // The channel: the conversation in view as the core last returned it, its members and the
  // room, the thread panel that is open (a member's name), and the mentions of the person
  // already announced.
  view: null,
  members: [],
  // The project's own checkout, when one is open in place of a conversation.
  workspace: null,
  // The Issues page: whose issues, which of them, and the one being read. Read from GitHub
  // when looked at and never kept. `fromIssue` is the draft a thread being made will open with.
  issues: null,
  fromIssue: null,
  // Messages whose envelope has been sent (seq -> when, 0 for one that was already old), and
  // whose receive icon the person has opened.
  flown: new Map(),
  mailSeen: new Set(),
  wireTimer: null,
  said: [],
  member: null,
  before: null,
  mentions: [],
  mentionsSeen: new Set(),
  sound: remembered("sound") === true,
  // Archived conversations are kept out of the list until asked for; the asking is this
  // window's own, like a folded project.
  archived: remembered("archived") === true,
  // A project or conversation whose name is being typed over, `{ kind, id }`.
  renaming: null,
  // First-launch setup: what this machine has of what Orochi needs, asked once when the window
  // opens and shown until something here can be routed to, or the person says later.
  setup: { asked: false, open: false, at: 0, view: null, chosen: new Set(), sandbox: null, details: false,
    decision: { place: null, model: null, key: {}, changing: false }, page: "agents" },
};

/// What this window remembered, if its storage can be read at all.
function remembered(key) {
  try {
    return JSON.parse(localStorage.getItem(key) || "[]");
  } catch {
    return [];
  }
}
function remember(key, value) {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // A window that cannot store this still works; it only forgets.
  }
}

function report(text) {
  el("notice").textContent = text;
}

function text(tag, className, value) {
  const node = document.createElement(tag);
  if (className) node.className = className;
  if (value !== undefined) node.textContent = value;
  return node;
}

/// What a seat is doing before it has said anything, in words rather than a state name.
const AT = {
  choosing: "choosing an agent…",
  starting: "starting up…",
  working: "working…",
  checking: "Running checks",
  asking: "waiting for your answer",
  done: "done",
  failed: "failed",
};
/// The words the markup ships with, said again in the window's language once it is open.
const LABELS = {
  "office-btn": "Office",
  "assistant-btn": "Orochi Brain",
  activity: "Activity",
  "mobile-btn": "Mobile",
  "new-thread": "New thread",
  "settings-btn": "Settings",
  "projects-label": "Projects",
  "composer-hint": "Cmd-Enter to send · Enter for a new line",
  send: "Send",
  interrupt: "Stop",
  "say-hint": "Delivered when the agent next checks.",
  "member-also-label": "also send to the channel",
  "member-send": "Reply",
  "office-title": "Office",
};

/// The window's own words. It says them in the language the machine is set to, because a
/// Japanese conversation framed in English labels reads as two things at once. A language it
/// has no words for gets English; nothing is half-translated.
const WORDS = {
  ja: {
    "Auto": "Auto",
    "Sign in and select the agents you want to use. Refresh models reads the model list from each enabled agent.": "使用するエージェントにサインインしてチェックを入れます。「モデルを更新」で有効なエージェントからモデル一覧を取得できます。",
    "what you want it for…": "何に使いたいか…",
    "Orochi selects checked models by cost and past results. Notes beside a model guide which tasks it gets. Propose a roster uses a model to select and save a list you can edit.": "チェックを入れたモデルから、コストと過去の実績に応じて選びます。モデルの横に用途を書くと、その作業で優先されます。「AIで候補を提案」はモデルを使って選択内容を保存します。後から変更できます。",
    "One line each, in your own words. For example:\nSmall edits go to the local model.\nDesign questions go to Claude.\nKeep diffs small.": "1行に1つ、あなたの言葉で。例:\n小さな修正はローカルモデルに。\n設計の相談は Claude に。\n差分は小さく。",
    "Your preferences": "あなたの好み",
    "Read when a task is routed: a preference tilts the choice toward or away from an agent or model, and never overrides the list under Agents and models. Agents never write this, and it is never sent to a routing adviser.": "作業の振り分け時に読まれます。好みは、あるエージェントやモデルを選びやすく／選びにくくするだけで、「エージェントとモデル」の一覧を覆すことはありません。エージェントがここに書き込むことはなく、ルーティングの助言役に送られることもありません。",
    "whole account": "アカウント全体",
    "Keep conversations for (days; 0 keeps them until deleted)": "会話の保存期間（日数。0 は削除するまで保存）",
    "Record conversations at all": "会話を記録する",
    "Play a sound with notifications": "通知で音を鳴らす",
    "Verified counts are measured; weak signals are what you did next, which Orochi weighs far less. These are its own estimates.": "検証済みの件数は実測です。弱いシグナルはあなたの次の行動から読んだもので、Orochi はずっと軽く扱います。いずれも Orochi 自身の推定です。",
    "Waiting for a limit to lift": "上限の解除を待っています",
    "Switch branch": "ブランチを切り替え",
    "New branch…": "新しいブランチ…",
    "New branch": "新しいブランチ",
    "Move the sandbox's home?": "サンドボックスの置き場所を移しますか？",
    Move: "移す",
    "New file": "新しいファイル",
    "New folder": "新しいフォルダ",
    "New file…": "新しいファイル…",
    "New folder…": "新しいフォルダ…",
    "Rename…": "名前を変更…",
    "Development team": "開発チーム",
    "Latest team turn": "直近のチーム作業",
    "Lead seat": "主担当",
    "reads only": "読み取り専用",
    "Handed over": "引き継ぎ済み",
    "Checks passed": "検査合格",
    "Sent messages": "送信",
    "Checks unavailable": "検査なし",
    verified: "検証済み",
    "Team finished": "終了",
    "Team stopped": "中断",
    "Stop everyone on this request": "この依頼の全員を停止",
    "This request is no longer running or has already been stopped.": "この依頼は既に終了したか、停止が依頼されています。",
    "Checking work": "検査中",
    "This conversation was not divided into parts.": "この会話は分割されていません。",
    "Who may do the work": "作業を任せる相手",
    "Propose a roster": "AIで候補を提案",
    "Refresh models": "モデルを更新",
    "Find installed CLIs": "インストール済みのCLIを検出",
    "Check this computer without starting an agent or contacting the registry.": "エージェントの起動やレジストリへの接続なしで、この端末を確認します。",
    "Found on this computer": "この端末で検出",
    "No new CLIs found.": "新しいCLIは見つかりませんでした。",
    "Sign in to {name}…": "{name} にサインイン…",
    "Harnesses": "ハーネス",
    "Add from the ACP registry…": "ACPレジストリから追加…",
    "Reading the ACP registry…": "ACPレジストリを取得しています…",
    "Search by agent, registry ID or command": "エージェント名・レジストリID・コマンドで検索",
    "Add local ACP agent…": "ローカルのACPを追加…",
    "Local ACP launch": "ローカルのACPを登録",
    "Configure…": "設定して追加…",
    "Setup required": "設定が必要",
    "Registered locally": "ローカルで登録済み",
    "Only run a CLI you trust. Orochi opens a session in an empty folder without sending a prompt. The agent stays off until you enable it.": "信頼できるCLIだけを指定してください。空のフォルダでセッションを開き、プロンプトは送りません。登録後も有効にするまで割り当てません。",
    "Local agent ID": "エージェントID",
    "Display name (optional)": "表示名（任意）",
    "Provider ID (optional)": "プロバイダーID（任意）",
    "ACP version": "ACPバージョン",
    "v1 (default)": "v1（標準）",
    "v2 (preview)": "v2（プレビュー）",
    "Keep spaces inside a single argument. Do not add shell quotes, API keys or tokens.": "引数内の空白はそのまま入力します。シェルの引用符やAPIキー、トークンは入力しないでください。",
    "Check and register": "接続を確認して登録",
    "Use a new ID starting with a lowercase letter. Use lowercase letters, digits, hyphens and underscores.": "英小文字で始まり、英小文字・数字・ハイフン・アンダースコアのみを含む新しいIDを入力してください。",
    "Enter an executable and replace all placeholders in angle brackets.": "実行ファイルを指定し、< > で囲まれた項目をすべて置き換えてください。",
    "Checking ACP in an empty folder…": "空のフォルダでACP接続を確認中…",
    "Registered {name}. Enable it in the roster when ready.": "{name} を登録しました。利用するときは上の一覧で有効にしてください。",
    "Registered {name}. Use Sign in… on its card to connect your account.": "{name} を登録しました。該当するカードの「サインイン…」から認証してください。",
    "Could not register the local agent.": "ローカルのエージェントを登録できませんでした。",
    "ACP v2 preview": "ACP v2 プレビュー",
    "Open the desktop app to check a local ACP agent.": "ローカルのACP接続を確認するにはデスクトップアプリを開いてください。",
    "Choose deepseek, glm or groq. Configure LLM_API_KEY outside Orochi. The mock backend needs no account.": "deepseek、glm、groq から選び、LLM_API_KEY は Orochi の外で設定します。mock ならアカウントは不要です。",
    "Use an absolute path to a trusted agent or team YAML, or its Docker image reference.": "信頼できるエージェントまたはチームのYAMLファイルの絶対パスか、Dockerイメージ名を指定します。",
    "Use the trusted local bridge script and your fount host. Set FOUNT_URL, FOUNT_CHAR and FOUNT_API_KEY outside Orochi. Never paste a URL containing a key.": "手元のブリッジスクリプトの絶対パスと接続先を指定します。FOUNT_URL、FOUNT_CHAR、FOUNT_API_KEY は Orochi の外で設定し、キーを含むURLを貼り付けないでください。",
    "Specify a trusted command for reading the credential and a model ID. Do not enter the credential itself.": "認証情報を読み込む信頼できるコマンドと、モデルIDを指定します。認証情報そのものは入力しないでください。",
    "Enter the name of an existing localharness identity.": "作成済みの localharness のユーザー名を指定します。",
    "Specify a trusted local entry name from your Agent Bridge configuration.": "Agent Bridge の設定から、信頼できるローカルのエントリー名を指定します。",
    "Use the absolute path of ZenCODE’s zen executable. Other programs also use this name.": "ほかのアプリとコマンド名が重なるため、ZenCODE の zen 実行ファイルを絶対パスで指定します。",
    "Specify the absolute path of the trusted executable. Other programs may use the same name.": "ほかのアプリとコマンド名が重なる可能性があるため、信頼できる実行ファイルを絶対パスで指定します。",
    "Offline catalog": "オフライン一覧",
    "Muse Spark Code (unofficial)": "Muse Spark Code（非公式）",
    "Muse Code (community MSP adapter)": "Muse Code（非公式 MSP アダプター）",
    "Capy (community adapter)": "Capy（非公式アダプター）",
    "Chutes (community adapter)": "Chutes（非公式アダプター）",
    "Codebuff (community adapter)": "Codebuff（非公式アダプター）",
    "ZCode (community adapter)": "ZCode（非公式アダプター）",
    "Warp (community adapter)": "Warp（非公式アダプター）",
    "Warp Oz (community adapter)": "Warp Oz（非公式アダプター）",
    "Agent Bridge (community adapter)": "Agent Bridge（非公式アダプター）",
    "No matching ACP agents.": "該当するACPエージェントはありません。",
    "Could not add the agent.": "エージェントを追加できませんでした。",
    "Installed {name}. Choose Sign in… to connect your account.": "{name} を導入しました。「サインイン…」からアカウントを接続してください。",
    "Installed {name}, but the ACP check failed. Check its setup and try the connection again.": "{name} を導入しましたが、ACPに接続できません。設定を確認してから、もう一度接続を確認してください。",
    "Saved {name}. Automatic additions are off. Configure the agent in config.toml.": "{name} の設定を保存しました。自動追加がオフのため、config.toml でエージェントを設定してください。",
    "Filter ACP agents": "ACPエージェントを絞り込む",
    "All ACP agents": "すべてのACPエージェント",
    "In the registry": "レジストリ掲載",
    "Outside the registry": "レジストリ掲載外",
    "Matches · {count}": "{count}件",
    "Registry · {count}　Additional local commands · {local}": "レジストリ掲載 {count}件、掲載外の起動設定 {local}件",
    "Use Find installed CLIs to scan this computer.": "「インストール済みのCLIを検出」でこの端末を確認できます。",
    "Registry unavailable. Showing the offline catalog. Use Find installed CLIs to scan this computer.": "レジストリに接続できないため、オフライン一覧を表示しています。「インストール済みのCLIを検出」で端末を確認できます。",
    "The registry lists nothing.": "レジストリに登録がありません。",
    "Check {name}": "{name} の接続を確認",
    "Enable this agent above to check it.": "上の一覧で有効にすると接続を確認できます。",
    "Local CLI · outside the registry": "ローカルCLI · レジストリ掲載外",
    "Setup guide": "導入ガイド",
    "ACP not checked yet": "ACP接続は未確認です",
    "Start this CLI in an empty folder. Send no prompt and leave it off.": "空のフォルダでこのCLIを起動して接続だけを確認します。プロンプトは送信せず、無効のままにします。",
    "Asking the agent what it offers…": "エージェントの機能を確認しています…",
    "could not be asked": "接続を確認できませんでした",
    "authentication": "サインインが必要です",
    "Muse Code ACP is disabled by MUSE_EXPERIMENTAL_ACP.": "MUSE_EXPERIMENTAL_ACP の設定で Muse Code のACPが無効です。",
    "Muse Code ACP is disabled by MUSE_EXPERIMENTAL_SDK_ENABLED.": "MUSE_EXPERIMENTAL_SDK_ENABLED の設定で Muse Code のACPが無効です。",
    "found on this machine — off until you turn it on above": "この端末で検出 · 上の一覧で有効にできます",
    "detected on this machine": "この端末で検出",
    "No configured agent uses it.": "このハーネスを使うエージェントは未設定です。",
    "built in": "組み込み",
    "added": "追加済み",
    "Adding": "追加中",
    "Added": "追加しました",
    "Add": "追加",
    "models": "モデル",
    "not installed by Orochi": "手動インストールが必要",
    "No agents are configured.": "エージェントが設定されていません。",
    "No models listed yet.": "モデルはまだ一覧にありません。",
    "Not on this machine": "このマシンにはありません",
    "Set up…": "セットアップ…",
    "Nothing has been run yet.": "まだ何も実行されていません。",
    "What the routes have done": "ルートごとの実績",
    "No verified runs yet.": "検証済みの実行はまだありません。",
    "Choose a folder below to start working in it.": "下のフォルダを選ぶと、そこで作業を始められます。",
    "Asking an agent for a roster…": "エージェントにロスターを尋ねています…",
    "Starting every agent once to read what it offers…": "各エージェントを一度起動して、使えるものを読んでいます…",
    "The agent running this conversation stopped; the turn was left unfinished.": "この会話を動かしていたエージェントが止まり、ターンは未完了のままです。",
    "Refreshing…": "更新中…",
    "Delete every conversation": "すべての会話を削除",
    "This cannot be undone — click again": "取り消せません — もう一度クリック",
    "Page input": "ページへの入力",
    "Last turn": "直前のターン",
    "Branch": "ブランチ",
    "Send as a message": "メッセージとして送る",
    "See every team at work": "すべてのチームの作業を見る",
    "Every conversation, by what it needs": "すべての会話を、必要なこと順に",
    "Start a thread here": "ここでスレッドを始める",
    "Resize the sidebar": "サイドバーの幅を変える",
    "Conversation tabs": "会話のタブ",
    "Message": "メッセージ",
    "Thread": "スレッド",
    "Resize the thread": "スレッドの幅を変える",
    "Reply in thread": "スレッドに返信",
    "Conversation tabs, right side": "会話のタブ（右側）",
    "Resize the side pane": "サイドペインの幅を変える",
    "Message the team": "チームにメッセージ",
    "Read the folder again": "フォルダを読み直す",
    "Search files": "ファイルを検索",
    "Nothing selected": "未選択",
    "Work": "作業",
    "Thought": "思考",
    "Recent conversations": "最近の会話",
    "Commands": "コマンド",
    "Said in conversations": "会話の中の発言",
    "Search conversations, files and commands…": "会話・ファイル・コマンドを検索…",
    "Search conversations, files and commands": "会話・ファイル・コマンドを検索",
    "Keyboard shortcuts": "キーボードショートカット",
    "Organization": "組織",
    "A new file; nothing to compare it with.": "新しいファイルです。比べる相手がありません。",
    "Nothing in this scope.": "この範囲に変更はありません。",
    "Commit message": "コミットメッセージ",
    "Commit": "コミット",
    "Commit all": "すべてコミット",
    "to push": "件 未プッシュ",
    "to pull": "件 未プル",
    "Pull": "プル",
    "Pulled.": "プルしました。",
    "Pushed.": "プッシュしました。",
    "Pull request…": "プルリクエスト…",
    "A commit needs a message.": "コミットにはメッセージが必要です。",
    "Committed": "コミットしました:",
    "Nothing to commit: the folder is as the last commit left it.": "コミットするものはありません。フォルダは最後のコミットのままです。",
    "Staged": "ステージ済み",
    "Working tree": "作業ツリー",
    "Stage": "ステージ",
    "Unstage": "ステージから外す",
    "Stage all": "すべてステージ",
    "Unstage all": "すべて外す",
    "Discard changes": "変更を破棄",
    "Title (empty: taken from the commits)": "タイトル（空ならコミットから）",
    "What this changes and why": "何をなぜ変えたか",
    "Draft": "ドラフト",
    "Create pull request": "プルリクエストを作成",
    "Pushes the branch and opens the pull request on GitHub as you. It is public where the repository is.": "ブランチをプッシュし、あなたのアカウントで GitHub にプルリクエストを開きます。リポジトリが公開なら、これも公開されます。",
    "Pull request opened": "プルリクエストを開きました",
    "This conversation's worktree": "この会話のワークツリー",
    "Show": "表示",
    "Status": "状態",
    "Comment on": "コメント:",
    "Add comment": "コメントを追加",
    "Sent with your next message": "次のメッセージと一緒に送られます",
    "Reload from disk": "ディスクから読み直す",
    "What you typed and did not save will be lost.": "保存していない入力は失われます。",
    "Compared with the last commit": "最後のコミットとの比較",
    "Edited": "編集中",
    "Saved": "保存済み",
    "Load theirs": "ディスクの内容を読み込む",
    "Keep mine": "自分の内容で上書き",
    "This file changed on disk since you opened it.": "開いたあとに、このファイルはディスク上で変更されました。",
    "This file changed on disk while you were editing it.": "編集中に、このファイルはディスク上で変更されました。",
    "Comment": "コメント",
    "Close without saving?": "保存せずに閉じますか？",
    "Discard": "破棄",
    "Pause everything it has scheduled": "予定しているものをすべて一時停止",
    "Nothing changed in this conversation yet.": "この会話ではまだ何も変更されていません。",
    "Push": "プッシュ",
    "Publish branch": "ブランチを公開",
    "Delete this file?": "このファイルを削除しますか？",
    "Discard the changes?": "変更を破棄しますか？",
    "It was never committed, so it cannot be brought back.": "一度もコミットされていないため、元に戻せません。",
    "The file goes back to what was last staged or committed. This cannot be undone.": "ファイルは最後にステージまたはコミットした内容に戻ります。取り消せません。",
    "New terminal tab": "新しいターミナルタブ",
    "Run": "実行",
    "Run in a new terminal tab": "新しいターミナルタブで実行",
    "New browser tab": "新しいブラウザタブ",
    "The AI is using this page": "AI が操作しています",
    "Kept. The agent has already ended its turn: tell it to go on.": "保存しました。エージェントは返事を終えているので、続けるように伝えてください。",
    "Watch the agents' browser": "エージェントのブラウザを見る",
    "Open the simulator": "シミュレータを開く",
    "Split or join the view": "表示を分割／戻す",
    "Show the team": "チームを表示",
    "Show the work": "作業を表示",
    "Show changes": "変更を表示",
    "Ticket details": "チケット詳細",
    "Assignee": "担当",
    "Working now": "現在作業中",
    "waiting for a free member": "担当者の空き待ち",
    "Unassigned": "未割り当て",
    "Copy title": "タイトルをコピー",
    "Copy tickets in this column": "この列のチケットをコピー",
    "Import GitHub issue": "GitHub Issue を取り込む",
    "On board": "登録済み",
    "Projects unavailable": "Projects を取得できません",
    "Share": "共有",
    "You": "あなた",
    "Open a local project to use Artifact.": "ローカルのプロジェクトを開いてください。",
    "New document": "新規作成",
    "Import file": "取り込み",
    "Document title": "資料のタイトル",
    "Write or paste content": "本文を入力または貼り付け",
    "Share with projects": "プロジェクトと共有",
    "Shared projects can read this document and future edits.": "共有先では今後の更新も含めて閲覧できます。",
    "Revoke sharing": "共有解除",
    "Shared with this project": "共有された資料・閲覧のみ",
    "Search title, project or author": "タイトル・プロジェクト・作成者で検索",
    "Keep project knowledge here, outside Git.": "チームの資料を Git の外に保存できます。",
    "Visible to this project. Saved outside Git.": "このプロジェクト内で共有し、Git の外に保存します。",
    "Maximum file size is 1 MiB.": "ファイルの上限は 1 MiB です。",
    "Delete document?": "資料を削除しますか？",
    "Plain text": "テキスト",
    "Copy board": "ボードをコピー",
    "Show all assignees": "全担当者を表示",
    "Show the board": "ボードを表示",
    Board: "ボード",
    "To do": "未着手",
    Doing: "進行中",
    Blocked: "保留",
    "Show all": "すべて表示",
    "Show fewer": "たたむ",
    Task: "タスク",
    "Add a task of your own": "自分のタスクを追加",
    "Widen the board, or put it back": "ボードを広げる／戻す",
    "Nothing on the board yet": "まだタスクはありません",
    "What the agents plan and take on appears here as tickets, and moves as they work. You can add tasks of your own.": "エージェントが計画したこと・引き受けたことがチケットとして並び、作業に合わせて動きます。自分のタスクも追加できます。",
    "Open questions": "未解決の質問",
    "By owner": "担当別",
    "Recent moves": "最近の動き",
    "Show only this one's tickets": "この担当のチケットだけを目立たせる",
    "{n} left the team": "{n}人がチームを離れました",
    Decisions: "決定事項",
    wave: "ウェーブ",
    "Its own checklist": "担当者自身のチェックリスト",
    "not asked yet": "未依頼",
    "request": "依頼",
    "owner finished, not updated": "担当は終了・未更新",
    "nobody is on it": "止まっています",
    "Its owner is no longer working and the lead has not moved this step. The lead is told at its next turn.": "担当はもう作業していませんが、リードがこのステップを動かしていません。次のターンでリードに伝えます。",
    "It still says under way and nobody is at work. The lead is told at its next turn.": "進行中のままですが、いま誰も作業していません。次のターンでリードに伝えます。",
    "Ask the team": "依頼する",
    "Open its thread": "スレッドを開く",
    "What needs doing?": "やってほしいことを書く…",
    "Please take task #{n} on the board: {title}": "ボードのタスク #{n} をお願いします：{title}",
    "Enter adds it and hands it to the team now": "Enter で追加し、そのままチームに渡します",
    "Enter adds it · ask the team for it when you want it started": "Enter で追加 · 始めたいときに「依頼する」",
    "Show files": "ファイルを表示",
    "Stop the agent": "エージェントを止める",
    "Theme: follow the system": "テーマ: システムに合わせる",
    "Theme: light": "テーマ: ライト",
    "Theme: dark": "テーマ: ダーク",
    "Check for updates": "アップデートを確認",
    "Everywhere": "どこでも",
    "In a conversation": "会話の中",
    "Send the message": "メッセージを送信",
    "Find a file": "ファイルを探す",
    "Close the tab": "タブを閉じる",
    "Go to a tab": "タブへ移動",
    "Next tab": "次のタブ",
    "Stop the agent, when the message box is empty": "エージェントを止める（入力欄が空のとき）",
    "Take back the last message, in an empty message box": "直前のメッセージを呼び戻す（入力欄が空のとき）",
    "Mention a member or a file": "メンバーやファイルに言及",
    "Commands, at the start of a message": "コマンド（メッセージの先頭で）",
    "In a file": "ファイルの中",
    "Find in the file": "ファイル内を検索",
    "Save the file": "ファイルを保存",
    "Address bar, in a browser tab": "アドレスバー（ブラウザタブで）",
    "Start a new conversation here": "ここで新しい会話を始める",
    "Open a terminal tab": "ターミナルタブを開く",
    "Open a browser tab": "ブラウザタブを開く",
    "Appearance": "外観",
    "Light or dark, or whichever the system is in.": "ライトかダーク、またはシステムの設定に合わせます。",
    "System": "システム",
    "Light": "ライト",
    "Dark": "ダーク",
    "Text size": "文字サイズ",
    "The size of everything the window says.": "ウィンドウ全体の文字の大きさです。",
    "Small": "小",
    "Large": "大",
    "Larger": "特大",
    "Language": "言語",
    "The window opens again in the language chosen.": "選んだ言語でウィンドウを開き直します。",
    "Every key the window answers to.": "このウィンドウで使えるすべてのキー。",
    "General": "一般",
    "Agents and models": "エージェントとモデル",
    "Preferences": "好み",
    "Accounts": "アカウント",
    "Insights": "インサイト",
    "MCP servers": "MCP サーバー",
    Skills: "スキル",
    Plugins: "プラグイン",
    "Execution profiles": "実行プロファイル",
    "Offline preview": "オフラインプレビュー",
    "No saved capabilities for this selection. Run orochi agents --discover before previewing.": "この条件で使えるモデル情報がありません。事前に orochi agents --discover で取得してください。",
    "Agents without saved capabilities": "モデル情報のないエージェント",
    "Agent ID": "エージェント ID",
    "Model ID": "モデル ID",
    "Automatic": "自動選択",
    "Preview a read-only seat": "読み取り専用の担当として確認",
    "Task classification": "依頼の分類",
    "Other eligible routes": "ほかの候補",
    "Unmet profile requirements": "満たせなかったプロファイルの条件",
    "Hooks cannot run inside a sandbox. A before hook will block the request.": "サンドボックス内ではフックを使えません。送信前のフックがあると依頼が止まります。",
    "Describe a task to try with the saved profiles": "保存済みの設定で試したい依頼を入力",
    "Preview route": "選択結果を確認",
    "Choose a folder and enter a task.": "フォルダを選び、依頼を入力してください。",
    "Matched profiles": "適用プロファイル",
    "Skipped servers": "利用できないサーバー",
    "Hooks": "フック",
    "System instructions": "システム指示",
    "characters": "文字",
    "Native append": "アダプター経由の追記",
    "Prompt preamble": "プロンプトの先頭に追加",
    "Capabilities saved": "能力情報の保存日時",
    "Uses saved capabilities. No agent, model or hook runs.": "保存済みの能力情報を使います。エージェント・モデル・フックは起動しません。",
    "Reload profiles": "再読み込み",
    "New profile": "新規プロファイル",
    "Profiles apply in order. Matching tool lists intersect. The last matching effort wins.": "上から順に適用します。スキルと MCP は一致した設定すべてで許可したものに絞り、推論強度は最後の指定を使います。",
    "No profiles yet. You can preview the current defaults below.": "プロファイルはまだありません。下のプレビューで現在の設定を試せます。",
    "Preferred": "優先",
    "Move up": "上に移動",
    "Move down": "下に移動",
    "Read-only seats": "読み取り専用の担当",
    "Other seats": "通常の担当",
    "All routes": "すべての組み合わせ",
    "Required MCP servers": "必須 MCP サーバー",
    "e.g. API review": "例　API レビュー",
    "Match routes": "適用条件",
    "Agent IDs": "エージェント ID",
    "Model IDs": "モデル ID",
    "Task types": "タスクの種類",
    "Languages": "言語",
    "Task complexity": "タスクの難易度",
    "Seat": "担当",
    "Any seat": "すべての担当",
    "Separate values with commas. Empty filters match all. Use * in names. Complexity accepts the four levels shown.": "複数の値はカンマで区切ります。空欄はすべてに一致します。名前には * が使えます。難易度は表示の4段階から指定します。",
    "Routing": "実行先の選択",
    "Reasoning effort": "推論強度",
    "Session mode": "セッションモード",
    "Exact adapter value": "アダプターの値を指定",
    "Required reasoning value": "必須の推論強度",
    "Only models offering this exact value can be selected. Use the agent and model filters to limit this rule.": "指定した値を使えるモデルだけが候補になります。適用範囲はエージェント・モデルの条件で絞れます。",
    "Enter a reasoning value.": "推論強度の値を入力してください。",
    "Inherit": "引き継ぐ",
    "simple": "低",
    "normal": "標準",
    "complex": "高",
    "extreme": "最高",
    "Prefer matching routes": "一致する組み合わせを優先する",
    "Tools": "ツール",
    "Only selected": "指定したものだけ",
    "Names": "名前",
    "Enter names for each selected list.": "「指定したものだけ」を選んだ場合は名前を入力してください。",
    "Orochi appends these instructions through the adapter when supported. Other agents receive a prompt preamble.": "対応するアダプターではシステム指示に追記し、その他ではプロンプトの先頭に追加します。",
    "Use trusted local commands. Before hooks can stop dispatch or add context. After hooks report the result.": "信頼できるローカルコマンドを指定してください。実行前のフックは送信を止めたり、補足情報を加えたりできます。実行後のフックには結果を渡します。",
    "Event": "実行タイミング",
    "Before prompt": "プロンプト送信前",
    "After prompt": "応答後",
    "Timeout in seconds": "制限時間（秒）",
    "Executable name or absolute path": "実行ファイル名または絶対パス",
    "Arguments as a JSON array": "引数（JSON 配列）",
    "Send task text to this hook": "このフックに依頼文を渡す",
    "Hook arguments must be an array of strings.": "フックの引数は文字列の配列で入力してください。",
    "Remove hook": "フックを削除",
    "Add hook": "フックを追加",
    "Save profile": "プロファイルを保存",
    "Remove this profile?": "プロファイルを削除しますか？",
    "Execution profiles can limit which servers a session gets. A remote sign-in is shared by agents using that server.": "実行プロファイルで、各セッションに渡すサーバーを絞り込めます。リモートのログイン情報は、そのサーバーを使うエージェントで共有します。",
    "Execution profiles can narrow the skill list. Agents read a skill file when the work calls for it.": "実行プロファイルでスキルを絞り込めます。エージェントは作業に必要なスキルのファイルを読みます。",
    "Execution profiles can filter plugin skills, commands and MCP servers. Configure local hooks separately in a profile.": "プラグインのスキル、コマンド、MCP サーバーを実行プロファイルで絞り込めます。ローカルのフックはプロファイルに別途設定してください。",
    "Use what this machine's CLIs have": "この Mac の CLI に入っているものも使う",
    "Skills in ~/.claude/skills, ~/.codex/skills and ~/.agents/skills, and the plugins Claude Code has installed.":
      "~/.claude/skills・~/.codex/skills・~/.agents/skills のスキルと、Claude Code に入っているプラグインです。",
    "Add a server": "サーバーを追加",
    "Add a skill folder": "スキルのフォルダを追加",
    "Write a skill": "スキルを書く",
    "Install a plugin": "プラグインを入れる",
    "A folder, a Git address, or owner/repo on GitHub": "フォルダ、Git のアドレス、または GitHub の owner/repo",
    Install: "入れる",
    "Installing…": "入れています…",
    "Which plugin?": "どのプラグインを入れますか？",
    "Sign in": "ログイン",
    "Sign out": "ログアウト",
    "Signing in in the browser…": "ブラウザでログインしています…",
    Edit: "編集",
    Remove: "削除",
    Use: "使う",
    "Don't use": "使わない",
    "From the config file": "設定ファイル",
    "From plugin": "プラグイン",
    "From this project's .mcp.json": "このプロジェクトの .mcp.json",
    "Runs on this machine": "この Mac で起動",
    "Signed in": "ログイン済み",
    "Needs sign-in": "ログインが必要",
    "Show earlier messages": "以前のメッセージを表示",
    "Sign-in expired": "ログインの期限切れ",
    "No sign-in needed": "ログイン不要",
    "Key in its headers": "ヘッダーにキーあり",
    "Unreachable": "つながりません",
    "Approved": "承認済み",
    "Not decided": "未決定",
    "Refused": "使わない",
    "No MCP servers yet.": "MCP サーバーはまだありません。",
    "No skills yet.": "スキルはまだありません。",
    "No plugins yet.": "プラグインはまだありません。",
    Name: "名前",
    Type: "種類",
    Command: "コマンド",
    "Arguments, one per line": "引数（1行に1つ）",
    "Environment, NAME=value per line": "環境変数（1行に NAME=value）",
    "Headers, Name: value per line": "ヘッダー（1行に Name: value）",
    "A value shown as [redacted] is kept as it is.": "[redacted] と表示された値は今のまま残ります。",
    "When to use it": "いつ使うか",
    Instructions: "手順",
    "Left out": "使わないもの",
    command: "コマンド",
    on: "オン",
    "Remove {name}?": "{name} を削除しますか？",
    "Agent roles": "エージェントの役割",
    "Issues": "Issue",
    "Open issues": "オープン",
    "Closed issues": "クローズ",
    "All issues": "すべて",
    "Read GitHub again": "GitHub を読み直す",
    "Reading GitHub…": "GitHub を読み込み中…",
    "The issues could not be read.": "Issue を読み取れませんでした。",
    "No open issues.": "オープンな Issue はありません。",
    "No closed issues.": "クローズされた Issue はありません。",
    "No issues.": "Issue はありません。",
    "Choose an issue to read it.": "Issue を選ぶと内容を表示します。",
    "No description.": "説明はありません。",
    "Start a thread": "スレッドを開始",
    "Leave a comment…": "コメントを書く…",
    "Comment on GitHub": "GitHub にコメント",
    "Commenting…": "コメント中…",
    "Posted to GitHub as you, for everyone who can see the issue · Cmd-Enter": "あなたの名前で GitHub に投稿され、Issue を見られる全員に公開されます · Cmd-Enter",
    "Sign in to GitHub…": "GitHub にサインイン…",
    "It opens Terminal on `gh auth login`. The page reads GitHub again when you come back.": "ターミナルで `gh auth login` を開きます。戻ってくると GitHub を読み直します。",
    "Install the GitHub CLI": "GitHub CLI をインストール",
    "Installing the GitHub CLI…": "GitHub CLI をインストール中…",
    "Orochi reads GitHub through the GitHub CLI (gh). It is put in Orochi's own folder; nothing else on this machine changes.": "Orochi は GitHub CLI (gh) を通して GitHub を読みます。Orochi 専用のフォルダーに入れるだけで、このマシンのほかの設定は変わりません。",
    "Start in a worktree": "worktree で開始",
    "Open on GitHub": "GitHub で開く",
    "opened this": "が作成",
    "commented": "がコメント",
    "{n} more comments are on GitHub.": "ほかに {n} 件のコメントが GitHub にあります。",
    "The newest {n} are shown; the rest are on GitHub.": "新しい順に {n} 件を表示しています。残りは GitHub にあります。",
    "The issue is in the message box. Say what should be done with it, then send.": "Issue の内容をメッセージ欄に入れました。何をしてほしいかを書いて送信してください。",
    "Open issue": "オープン",
    "Closed issue": "クローズ",
    "The roles could not be read.": "役割を読み取れませんでした。",
    "Changes apply to new work in the next conversation turn. Running agents keep their current role.": "変更は次の会話ターンから新しい作業に反映されます。実行中のエージェントは現在の役割を使い続けます。",
    "Role saved.": "役割を保存しました。",
    "Role name": "役割名",
    "What this role does": "役割の指示",
    "May change files": "ファイルを変更できる",
    "May lead a team": "チームを率いることができる",
    "Roles this lead may hire (comma-separated; blank means any)": "起動できる役割（カンマ区切り、空欄はすべて）",
    "Maximum direct reports (blank uses the organization limit)": "直属メンバーの上限（空欄は組織の上限）",
    "Add role": "役割を追加",
    "Save role": "役割を保存",
    "Restore default": "既定に戻す",
    "Delete role": "役割を削除",
    "New role": "新しい役割",
    "That role already exists.": "その役割はすでにあります。",
    "Team leads can hire members only when organization teams are enabled and the team depth is at least 2.": "役割のリードがメンバーを起動するには、組織チームの有効化とチーム階層の上限を2以上にする必要があります。",
    "Enable organization teams": "組織チームを有効にする",
    "Maximum team depth": "チーム階層の上限",
    "Concurrent sessions including the lead": "同時に動く人数の上限（責任者を含む）",
    "Direct reports per lead": "リード1人あたりの直属人数の上限",
    "Choose a limit from 1 to 64.": "人数の上限は1〜64の整数で入力してください。",
    "Orochi sizes each team to the work and available quota. Independent writers use separate Git worktrees.": "作業範囲と残りの利用枠に応じて人数が決まります。並行して実装するメンバーには個別のGit作業ツリーが割り当てられます。",
    "Team seats": "参加枠",
    "Implementation": "実装",
    "Saved patch": "パッチに保管",
    "Merged changes": "統合済み",
    "Workspace open": "統合待ち",
    "Save team settings": "チーム設定を保存",
    "Enter a positive team depth.": "チーム階層の上限は1以上で入力してください。",
    "Team settings saved.": "チーム設定を保存しました。",
    "Reload roles": "役割を再読み込み",
    "Enter a role name using lowercase letters, numbers or hyphens, an instruction, and a positive report limit.": "役割名は英小文字・数字・ハイフンで入力し、指示と正の人数上限を指定してください。",
    "New thread": "新しいスレッド",
    "New thread in a worktree": "worktree で新しいスレッド",
    "New conversation": "新しい会話",
    Projects: "プロジェクト",
    Settings: "設定",
    "Added by an agent": "エージェントが追加",
    "Add a project": "プロジェクトを追加",
    "Cmd-Enter to send · Enter for a new line": "⌘Enter で送信 · Enter で改行",
    Send: "送信",
    Stop: "停止",
    "Cancel wait": "待機を取り消す",
    "Message…": "メッセージ…",
    "How far should Orochi take each request?": "Orochi が各依頼をどこまで進めるか",
    "One agent, one pass: quick answers and small changes": "一人で一回。すぐ答える質問や小さな変更に",
    "What the request calls for, to its end if large": "依頼に合わせて自動。丸ごとの開発は最後まで続ける",
    "Always plan, do and review, with a reviewer alongside": "必ず設計・実装・レビュー。レビュー役も付ける",
    "Keep the team working until everything asked is done": "頼んだことが全部終わるまでチームが続ける",
    "Message the team…": "チームにメモ…",
    "Delivered when the agent next checks.": "エージェントが次に確認したときに届きます。",
    "Starting the agent…": "エージェントを起動しています…",
    "Output": "出力",
    "Orochi is deciding how to carry this on…": "Orochi が続きの進め方を決めています…",
    Image: "画像",
    "Preparing the conversation": "会話を準備",
    "Reading the request": "依頼を読み取り",
    "Waiting for free memory": "メモリの空きを待っています",
    "Preparing the sandbox": "サンドボックスを準備",
    "Choosing the agent": "エージェントを選択",
    "Starting the agent": "エージェントを起動",
    "Creating the sandbox": "サンドボックスを作成",
    "Setting up the sandbox host and the sandbox": "サンドボックスの環境一式を用意",
    "Creating the worktree": "ワークツリーを作成",
    "Opening the conversation": "会話を作成",
    "You can send more messages while you wait.": "待っている間もメッセージを送れます。",
    "Attach files": "ファイルを添付",
    "A message carries up to 10 files.": "1 つのメッセージに添付できるのは 10 個までです。",
    "Some pasted pictures could not be read.": "貼り付けた画像の一部を読み込めませんでした。",
    "Starting the sandbox VM…": "サンドボックスの VM を起動しています…",
    "choosing an agent…": "エージェントを選んでいます…",
    "starting up…": "起動しています…",
    "working…": "作業しています…",
    "Running checks": "自動検証中",
    "Tests": "テスト",
    "Type check": "型チェック",
    "Lint": "Lint",
    "Build": "ビルド",
    "Working-tree diff": "作業ツリーの差分",
    "Staged diff": "ステージ済みの差分",
    "Check elapsed: {time}": "検証開始から {time}",
    "Check time limit: {time}": "この検証の制限時間 {time}",
    "Last update {time} ago": "前回の更新から {time}",
    "ago": "前",
    "waiting for your answer": "あなたの返答を待っています",
    done: "完了",
    "Open the question": "質問を開く",
    failed: "失敗",
    everyone: "全員",
    "No folder": "フォルダ未選択",
    Recent: "最近",
    "Nowhere yet.": "まだありません。",
    "Open folder…": "フォルダを開く…",
    Project: "プロジェクト",
    "Runs on": "実行先",
    "This computer": "このコンピューター",
    "Sandbox · container": "サンドボックス · コンテナ",
    "Sandbox · VM": "サンドボックス · VM",
    "This computer · runs in sandbox": "このコンピューター · 実行はサンドボックス",
    "The agents run here, signed in as they are; tests, servers, Docker and Supabase run in a Linux sandbox of its own.":
      "エージェントはこのコンピューターでいつものサインインのまま動き、テスト・サーバー・Docker・Supabase は専用の Linux サンドボックスで動きます。",
    "The agents run on this machine, as they always have.": "エージェントはこのマシン上で、これまでどおり動きます。",
    "A Linux container of its own with a Docker daemon inside. The folder is mounted, not copied.":
      "専用の Linux コンテナで動き、中で Docker デーモンが使えます。フォルダはコピーせずマウントします。",
    "A virtual machine of its own: the strongest separation, slower to start.":
      "専用の仮想マシンで動きます。分離は最も強く、起動は遅めです。",
    "Services started inside open at http://<port>-<project>.localhost:1355, and at 127.0.0.1 while the project is focused.":
      "中で起動したサービスは http://<ポート>-<プロジェクト>.localhost:1355 で、フォーカス中は 127.0.0.1 でも開けます。",
    "Choose a folder": "フォルダを選択",
    "Choose a folder…": "フォルダを選択…",
    "Choose a project…": "プロジェクトを選択…",
    "No projects yet. Add one with + on the left.": "プロジェクトがありません。左の ＋ から追加してください。",
    "This folder is already a project; where it runs is changed under Sandboxes.":
      "このフォルダはすでにプロジェクトです。実行先はサンドボックス画面で変更できます。",
    Advanced: "詳細設定",
    "Docker inside the sandbox": "サンドボックス内で Docker を使う",
    Cancel: "キャンセル",
    OK: "OK",
    Create: "作成",
    "Creating the sandbox…": "サンドボックスを作成しています…",
    Sandboxes: "サンドボックス",
    Setup: "初期設定",
    "Set up Orochi": "Orochi の初期設定",
    Storage: "保存場所",
    Resources: "リソース",
    Agent: "エージェント",
    Quit: "終了",
    "This computer": "このコンピューター",
    "There is room to spare.": "メモリには余裕があります。",
    "Memory is getting short, so what nobody uses is ended sooner.": "メモリが少なくなっているため、使われていないものを早めに終了します。",
    "Memory is almost used up. What nobody uses is ended at once, and agents are started one at a time.": "メモリがほとんど残っていません。使われていないものはすぐに終了し、エージェントは 1 つずつ起動します。",
    "{n}% of {total} memory free": "メモリ {total} のうち {n}% が空き",
    "{n} moved to disk": "ディスクに退避 {n}",
    "processor load {n}%": "CPU の負荷 {n}%",
    "graphics {n}%": "GPU {n}%",
    "processor {n}%": "CPU {n}%",
    "port {n}": "ポート {n}",
    "ends in {n} min if nobody uses it": "使われなければ {n} 分後に終了",
    "Orochi holds nothing right now.": "Orochi が使っているものは、いまありません。",
    "Left running by an agent": "エージェントが残したプロセス",
    "App an agent opened": "エージェントが開いたアプリ",
    "An app an agent opened is never closed by Orochi itself, since it may hold work that is not saved. Quit asks it to close as its own menu does.": "エージェントが開いたアプリは、保存していない作業が残っているかもしれないため、Orochi が自動で閉じることはありません。「終了」を押すと、アプリのメニューから終了するのと同じように閉じます。",
    "Orochi mobile app": "Orochi モバイルアプリ",
    "Other computers": "他のコンピューター",
    "Pairing link": "ペアリングリンク",
    "Add computer": "コンピューターを追加",
    "Remove? It has to be connected again": "削除しますか？使うには連携し直す必要があります",
    "Smartphone": "スマートフォン",
    "Mobile": "モバイル",
    "Download Orochi Mobile": "Orochiモバイル版をダウンロード",
    "Coming soon": "配布準備中",
    "Connect your phone": "スマートフォンを連携",
    "Connect both devices to the same Tailscale network, then scan the pairing QR code in Orochi Mobile.": "両方の端末を同じTailscaleネットワークに接続し、Orochiモバイル版でペアリング用のQRコードを読み取ってください。",
    "Mobile connection settings": "モバイル接続の設定",
    "Without the app: see browser tabs in the phone's browser": "アプリを使わず、スマホのブラウザでブラウザタブを見る",
    "Computers you can open here": "ここから開けるコンピューター",
    "Computers that can open this one": "このコンピューターを開けるコンピューター",
    "Look again": "もう一度探す",
    "Found on Tailscale": "見つかったコンピューター",
    "Looking for your other computers…": "ほかのコンピューターを探しています…",
    "No other computer of yours was found on Tailscale.": "Tailscale 上に、あなたの他のコンピューターは見つかりませんでした。",
    "Let my other computers find this one and ask to connect": "自分の他のコンピューターから見つけて、連携を申請できるようにする",
    "Only computers signed in to Tailscale with your account can ask, and each one waits until you approve it here. An approved computer can read this one's conversations and give its agents work.": "申請できるのは、あなたのアカウントで Tailscale にログインしているコンピューターだけです。ここで承認するまでつながりません。承認したコンピューターは、このコンピューターの会話を読み、エージェントに指示できます。",
    "Turn on “Let my other computers find this one” there": "相手の「設定 → 他のコンピューター」で、連携の申請をオンにしてください",
    "Update Orochi there first": "先に相手の Orochi を更新してください",
    "Orochi is not open there, or takes no connections": "相手の Orochi が起動していないか、接続がオフです",
    "Connect": "連携する",
    "Approve this computer on {name}, if it shows the same number.": "{name} に同じ番号が表示されたら、そちらで承認してください。",
    "{name} wants to connect": "「{name}」が連携を申請しています",
    "Approve only if that computer shows this number. It will be able to read the conversations here and give the agents on this computer work.": "相手の画面に同じ番号が出ている場合だけ承認してください。承認すると、相手からここの会話を読み、このコンピューターのエージェントに指示できるようになります。",
    "Approve": "承認",
    "Decline the request": "却下",
    "That request is no longer waiting.": "この申請は、もう取り下げられたか期限が切れています。",
    "The request was declined there": "相手側で却下されました",
    "Nobody answered there in time. Ask again.": "時間内に承認されませんでした。もう一度申請してください。",
    "That computer is already being asked by another one. Try again shortly.": "相手は別のコンピューターからの申請に対応中です。少し待ってからやり直してください。",
    "That computer does not take requests. Turn them on there in Settings → Other computers.": "相手が申請を受け付けていません。相手の「設定 → 他のコンピューター」でオンにしてください。",
    "That computer is not on, or is not signed in to Tailscale as you": "相手の電源が入っていないか、あなたのアカウントで Tailscale にログインしていません",
    "Tailscale did not answer. Check that it is installed and signed in on this computer.": "Tailscale が応答しません。このコンピューターに入っていて、ログインしているか確認してください。",
    "Tailscale did not answer in time": "Tailscale から時間内に応答がありません",
    "Tailscale on this computer is not signed in as a person": "このコンピューターの Tailscale が、個人のアカウントでログインしていません",
    "Connect with a link instead": "リンクで連携する",
    "For a computer signed in to Tailscale with another account. Make a link on the computer to open and paste it on the other one. It works once, for five minutes: whoever has it can connect.": "Tailscale のアカウントが違うコンピューター用です。見られる側でリンクを作り、見る側に貼り付けてください。5 分間、1 回だけ使えます。リンクを持つ人は誰でも接続できるので、他の人に渡さないでください。",
    "Make a link to this computer": "このコンピューターへのリンクを作る",
    "Revoke? This computer is signed out": "解除しますか？相手はここを開けなくなります",
    "Removed here. That computer could not be reached, so it still lists this one until it is revoked there.": "この画面からは削除しました。相手に接続できなかったため、相手側の一覧には残っています。相手側で取り消してください。",
    "Choose the computer to look at": "表示するコンピューターを選ぶ",
    "Open its window": "ウィンドウで開く",
    "On {name}": "{name} にあります",
    "New thread on {name}": "{name} で新しいスレッド",
    "That computer": "相手のコンピューター",
    "{name} cannot be reached. Check that it is awake, on Tailscale, and lets devices connect.": "{name} に接続できません。スリープしていないか、Tailscale につながっているか、機器の接続を許可しているかを確認してください。",
    "{name} did not answer in time. Check that it is awake, on Tailscale, and lets devices connect.": "{name} から時間内に応答がありません。スリープしていないか、Tailscale につながっているか、機器の接続を許可しているかを確認してください。",
    "The link to {name} was lost. Trying again.": "{name} との接続が切れました。つなぎ直しています。",
    "{name} runs an older Orochi that cannot do this": "{name} の Orochi が古いため、この操作はできません。",
    "Nobody is at work on {name}.": "{name} では、いま誰も作業していません。",
    "Connecting…": "接続しています…",
    "not connected": "接続できていません",
    "Open in the browser": "ブラウザーで開く",
    "That address is on the other computer. It can only be opened there.": "相手のコンピューター上のアドレスのため、相手側でのみ開けます。",
    "No conversations in this project yet": "このプロジェクトにはまだ会話がありません",
    "Sending {name}…": "{name} を送っています…",
    "That can only be done on the computer itself.": "この操作は、そのコンピューター本体でのみ行えます。",
    "That computer no longer accepts this one. Remove it in Settings and pair again.": "相手のコンピューターがこのコンピューターを受け付けなくなりました。設定から削除して、もう一度ペアリングしてください。",
    "The code was wrong, already used, or older than five minutes. Make a new one.": "コードが違うか、使用済みか、5分を過ぎています。新しいコードを作ってください。",
    "That link is this computer's own": "これはこのコンピューター自身のリンクです",
    "That is not a pairing link. It starts with orochi://pair?": "ペアリングリンクではありません。orochi://pair? で始まるリンクを貼り付けてください",
    "Clone folder for the phone": "スマートフォンからのクローン先フォルダ",
    "Choose…": "選択…",
    "Clear": "解除",
    "Not chosen: a phone cannot clone a repository.": "未選択です。スマートフォンからはリポジトリをクローンできません。",
    "Allow a phone or another computer to connect over Tailscale": "Tailscale 経由でスマートフォンや他のコンピューターからの接続を許可する",
    "Start mobile server at login": "ログイン時にモバイルサーバーを起動",
    "Let a paired phone open a terminal": "ペアリングしたスマホからターミナルを開けるようにする",
    "A phone's terminal is a shell on this Mac in the conversation's folder, as the window's terminal tab is. Turning this off ends any a phone has open.": "スマホのターミナルは、ウィンドウのターミナルタブと同じく、この Mac の会話のフォルダで動くシェルです。オフにすると、スマホで開いているものも終わります。",
    "After you log in to this Mac, paired phones can connect over Tailscale while the Orochi window is closed.": "この Mac にログインすると、Orochi のウィンドウを閉じていても、ペアリング済みのスマートフォンから Tailscale 経由で接続できます。",
    "Listening on": "待ち受け中",
    "Not running.": "起動していません。",
    "Off. Nothing is listening.": "オフです。何も待ち受けていません。",
    "The server listens only on this machine's Tailscale address, so only devices on your tailnet can reach it, and each phone needs the code shown here once.":
      "サーバーはこのマシンの Tailscale アドレスでのみ待ち受けるため、tailnet 内の端末だけが接続でき、各スマートフォンはここに表示するコードを一度入力する必要があります。",
    "Pair a phone": "スマートフォンをペアリング",
    "Set up private HTTPS": "プライベート HTTPS を設定",
    "Copy setup command": "設定コマンドをコピー",
    "Run this command on this desktop once, approve Tailscale’s HTTPS setup if prompted, then show the QR code. Use a signed-in Tailscale device to scan it.": "このデスクトップで一度だけ以下のコマンドを実行し、求められた場合は Tailscale の HTTPS 設定を承認してください。その後 QR コードを表示し、Tailscale にサインインしたスマートフォンで読み取ってください。",
    "Phones connect through private Tailscale HTTPS and pair with a one-time code.": "スマートフォンは Tailscale のプライベート HTTPS に接続し、使い切りのコードでペアリングします。",
    "QR code for pairing": "ペアリング用の QR コード",
    "Valid once, until": "一度だけ有効、期限",
    "Scan the QR from the Orochi app on your phone.": "スマートフォンの Orochi アプリで QR を読み取ってください。",
    "New code": "新しいコード",
    "Machine id": "マシン ID",
    "Name shown on the phone": "スマートフォンに表示する名前",
    "Copy link": "リンクをコピー",
    "Copied": "コピーしました",
    "yes": "はい",
    "Required": "必須です",
    "Does not match": "形式が違います",
    "Too short": "短すぎます",
    "Too long": "長すぎます",
    "Not a number": "数値を入力してください",
    "Too small": "小さすぎます",
    "Too large": "大きすぎます",
    "Not an email address": "メールアドレスの形式ではありません",
    "Not valid": "正しくありません",
    "no": "いいえ",
    "Or enter by hand in the app: ": "QR を使えない場合はアプリに手入力してください：",
    Host: "ホスト",
    Port: "ポート",
    Code: "コード",
    "Show QR code": "QR コードを表示",
    "Paired phones": "ペアリング済みのスマートフォン",
    "None yet.": "まだありません。",
    "last seen": "最終接続",
    paired: "ペアリング日",
    Revoke: "解除",
    "Revoke? This phone is signed out": "解除しますか？このスマートフォンはサインアウトされます",
    "Helpers' worktrees": "ヘルパーのワークツリー",
    "Each conversation's writing helpers work in worktrees here, one folder per repository. Ones already open stay where they are.":
      "会話のヘルパーが書き込み作業をするワークツリーを、リポジトリごとのフォルダに作ります。すでに開いているものは今の場所に残ります。",
    "Decision model downloads": "決定モデルのダウンロード先",
    "llama.cpp and a decision model run on this machine are downloaded here. One downloaded elsewhere is downloaded again when it is next used.":
      "このマシンで動かす決定モデルと llama.cpp をここにダウンロードします。別の場所にあるものは、次に使うときにダウンロードし直します。",
    "Sandbox VM": "サンドボックスの VM",
    "The Lima VM that runs Incus, with every sandbox's disk. A VM already made stays where it is; the new place starts without one.":
      "Incus を動かす Lima の VM と、各サンドボックスのディスクを置きます。作成済みの VM は今の場所に残り、新しい場所では VM を作り直します。",
    default: "既定",
    "{n} GB free": "空き {n} GB",
    "{n} GB used": "使用 {n} GB",
    "VM: {state}": "VM: {state}",
    "not used with this sandbox client": "このサンドボックスの方式では使いません",
    "Use the default": "既定に戻す",
    "Each conversation's writing helpers work in worktrees here. Ones already open stay where they are.":
      "会話のヘルパーが書き込み作業をするワークツリーをここに作ります。すでに開いているものは今の場所に残ります。",
    Save: "保存",
    Default: "既定",
    "the repository's path": "リポジトリのパス",
    "its folder name": "リポジトリのフォルダ名",
    "a short digest of its path": "パスから作る短いハッシュ",
    "A folder naming no variable gets {name}-{hash} added, so two repositories never share one.":
      "変数を含まないフォルダには {name}-{hash} を付け足し、リポジトリ同士が同じフォルダを使わないようにします。",
    "The sandbox VM stays where it is, and a new one will be made in the new place when a sandbox is next needed. Continue?":
      "今のサンドボックス VM は元の場所に残り、次にサンドボックスが必要になったとき新しい場所に VM を作ります。続けますか？",
    "Saved. It applies from the next run.": "保存しました。次の実行から反映されます。",
    "Decision model": "決定モデル",
    Agents: "エージェント",
    Back: "戻る",
    Next: "次へ",
    "A project's tests, servers and Docker can run in a Linux sandbox of its own instead of on this computer.":
      "プロジェクトのテストやサーバー、Docker を、このコンピューターではなく専用の Linux サンドボックスで動かせます。",
    "Orochi reads each request with a decision model to choose who does it: what kind of work it is and how hard.":
      "Orochi は依頼ごとに決定モデルで、どんな作業か・どれくらい難しいかを読み取り、担当を選びます。",
    "On this machine": "このマシンで実行",
    "In the cloud": "クラウドで実行",
    None: "使わない",
    "Downloaded now; requests never leave this machine.": "選ぶとすぐダウンロードします。依頼はこのマシンから出ません。",
    "Each request's text is sent to the provider, with its API key.": "依頼の本文を提供元に送ります。提供元の API キーが必要です。",
    "Route by keywords alone.": "キーワードだけで振り分けます。",
    "on this machine": "このマシンで実行",
    "on {provider}": "{provider} で実行",
    "the cloud": "クラウド",
    Recommended: "推奨",
    "This machine has {memory} GB of memory and room for the {size} download.":
      "このマシンはメモリが {memory} GB あり、{size} のダウンロードにも余裕があります。",
    "This machine is short of memory or disk for the recommended model.":
      "このマシンでは、推奨モデルを動かすにはメモリかディスクが足りません。",
    "llama.cpp has no build for this machine.": "このマシン向けの llama.cpp がありません。",
    "Measured here: kind of work right {right} of {of}": "Orochi の測定：作業の種類 {of} 件中 {right} 件正解",
    "Not measured here": "Orochi では未測定",
    "kev 4B, built on Qwen3.5; reads Japanese and English": "Qwen3.5 ベースの kev 4B。日本語と英語を読めます",
    "lev, Interfaze's decision model": "Interfaze の決定モデル lev",
    "Laya multilingual, an encoder that reads 100+ languages": "Laya の多言語版。100 以上の言語を読むエンコーダ",
    "Laya, an English-only encoder": "Laya（英語専用のエンコーダ）",
    "Julia-1, Supersonic Labs' small decision model": "Supersonic Labs の小さな決定モデル Julia-1",
    "TypeSafe Jev; closed weights, hosted only": "TypeSafe の Jev。重みは非公開で、クラウドのみ",
    "OpenAI gpt-6-luna on the Decisions API": "OpenAI の gpt-6-luna（Decisions API）",
    "{provider} API key": "{provider} の API キー",
    "Get a key": "キーを取得",
    "Use this": "これを使う",
    "Change…": "変更…",
    "Downloading {file}": "{file} をダウンロードしています",
    "Starting the decision model and asking it one question…": "決定モデルを起動して、1 問だけ試しています…",
    "That did not work. Choose again, or go without one.": "うまくいきませんでした。選び直すか、使わない設定にしてください。",
    "off · keyword profile only": "オフ（キーワードのみ）",
    "Orochi drives the coding CLIs installed and signed in on this computer. Nothing here can be used yet: choose what to install, then sign in.":
      "Orochi はこのコンピューターにインストールしてサインイン済みのコーディング CLI を動かします。まだ使えるものがありません。インストールするものを選び、サインインしてください。",
    "At least one agent is ready. Anything else can be added here later.":
      "使えるエージェントが少なくとも 1 つあります。ほかは後からここで追加できます。",
    "Node.js": "Node.js",
    "GitHub CLI": "GitHub CLI",
    "will be installed; it opens pull requests from helpers' worktrees": "インストールします。ヘルパーの worktree からプルリクエストを開くのに使います",
    "installed by Orochi": "Orochi がインストール",
    "too old; Node.js 22 or later will be installed": "古すぎます。Node.js 22 以降をインストールします",
    "will be installed under Orochi's data directory": "Orochi のデータディレクトリにインストールします",
    "not installed": "未インストール",
    "installed · not signed in": "インストール済み · 未サインイン",
    "installed · signed in": "インストール済み · サインイン済み",
    installed: "インストール済み",
    Install: "インストール",
    "How to install": "インストール方法",
    "Sign in…": "サインイン…",
    "Sign in to continue": "サインインが必要です",
    "credits": "クレジット",
    "I need you to sign in to {name}.": "{name} にログインしてください。",
    "I paused here because {name} needed a sign-in.": "{name} のログインが必要だったため、ここで作業を中断しました。",
    "Select Log in to start sign-in in Terminal. When done, ask me to continue.": "「ログイン」を押すとターミナルで認証が始まります。完了したら「続けて」と送ってください。",
    "Select Log in to start Muse in Terminal. Approve the device in your browser, then ask me to continue.": "「ログイン」を押すと Muse が開きます。ブラウザで端末を承認し、「続けて」と送ってください。",
    "Follow the instructions in Terminal, then ask me to continue.": "開いたターミナルの案内に従い、認証が済んだら「続けて」と送ってください。",
    "Log in": "ログイン",
    "Log in to {name}": "{name} にログイン",
    "Opening Terminal…": "ターミナルを開いています…",
    "Continue in Terminal": "ターミナルで続行",
    "This sign-in request is no longer pending.": "このログイン依頼はすでに終了しています。",
    "Open {name}’s thread": "{name} のスレッドを開く",
    "Sign in to pending agents": "認証が必要なエージェントにサインイン",
    "Each agent handles sign-in in Terminal.": "ターミナルで各エージェントの案内に従ってください。",
    "Finish signing in in Terminal, then continue here.": "ターミナルで認証を済ませてから、この会話を続けてください。",
    "No pending sign-ins. Use /login <agent> to choose one.": "認証待ちはありません。個別に指定するには /login エージェント名 を入力してください。",
    "Use /login, /login <agents> or /login --all.": "/login、/login エージェント名（複数可）、/login --all のいずれかを入力してください。",
    "Sign in again…": "再サインイン…",
    "Sign in together…": "まとめてサインイン…",
    "Agent accounts": "エージェントのアカウント",
    "Installing…": "インストール中…",
    "Installing. Node.js and the CLIs chosen go under Orochi's data directory; nothing on the system is changed.":
      "インストール中です。Node.js と選んだ CLI は Orochi のデータディレクトリに入り、システムには何も変更を加えません。",
    "Setup failed. Fix what it says below and try again.": "初期設定に失敗しました。下の内容を確認して再試行してください。",
    Later: "後で",
    "Update available": "利用可能なアップデート",
    "Orochi {version} is ready.": "Orochi {version} の準備ができています。",
    "Orochi {version} is available.": "Orochi {version} が利用できます。",
    "Downloading…": "ダウンロード中…",
    "Downloading… {percent}%": "ダウンロード中… {percent}%",
    "The download failed; it will be tried again.": "ダウンロードに失敗しました。もう一度試します。",
    "Conversations keep running.": "会話は中断されません。",
    "Conversations keep running; open terminals close.": "会話は中断されません。開いているターミナルは閉じます。",
    "Open terminals close.": "開いているターミナルは閉じます。",
    "Release notes": "リリースノート",
    Update: "更新",
    "Updating…": "更新中…",
    Done: "完了",
    "Sign-in opens in Terminal: the CLI opens a browser and takes the result at the keyboard.":
      "サインインはターミナルで開きます。CLI がブラウザを開き、結果をキーボードで受け取ります。",
    Sandbox: "サンドボックス",
    "Last checked": "最終確認",
    "Gateway": "ゲートウェイ",
    "Forwarded ports": "転送ポート",
    "IP address": "IPアドレス",
    "Disabled": "無効",
    "Enabled": "有効",
    "Environment": "実行環境",
    "Container": "コンテナ",
    "Sandbox settings": "サンドボックス設定",
    "Remote": "リモート",
    "Set up": "セットアップ",
    "Setting up the sandbox host, then the sandbox (several minutes the first time)…":
      "サンドボックスのホストを準備してから作成しています（初回は数分かかります）…",
    "not set up · comes down when a project first runs in one (Lima, a Linux VM, Incus and the image, a few hundred MB); tick to have it now":
      "未セットアップ · プロジェクトで初めて使うときに導入します（Lima・Linux VM・Incus・イメージ、数百 MB）。今入れるならチェック",
    "VM running": "VM 稼働中",
    "VM stopped": "VM 停止中",
    "not available on this machine": "このマシンでは利用できません",
    "Show details": "詳細を表示",
    "Hide details": "詳細を隠す",
    "of": "/",
    steps: "ステップ",
    "Setup finished.": "初期設定が完了しました。",
    "Setup was cancelled.": "初期設定をキャンセルしました。",
    "Writing the configuration file": "設定ファイルを書き込み",
    "Checking Node.js": "Node.js を確認",
    "Installing Node.js": "Node.js をインストール",
    "Installing Lima": "Lima をインストール",
    "Preparing the sandbox VM and Incus": "サンドボックス VM と Incus を準備",
    "Building the container image": "コンテナイメージをビルド",
    "Installing {agent}": "{agent} をインストール",
    "Preparing the ACP adapter for {agent}": "{agent} の ACP アダプタを準備",
    "Host VM": "ホスト VM",
    running: "稼働中",
    stopped: "停止中",
    missing: "見つかりません",
    unreachable: "接続できません",
    "not created": "未作成",
    "Incus host elsewhere": "別マシンの Incus ホスト",
    "Local Incus host": "ローカルの Incus ホスト",
    "Install and prepare local Incus and the container image. Administrator authorization may be required; progress appears below.": "ローカルに Incus とコンテナイメージを導入・準備します。管理者の認証が必要になる場合があります。進捗を下に表示します。",
    "Set up VM": "VM をセットアップ",
    "Initialize sandbox environment": "サンドボックス環境を初期化",
    "Install Lima if needed, prepare Incus and the container image. Existing installations are reused; progress appears below.": "必要に応じて Lima を導入し、Incus とコンテナイメージを準備します。既存環境は再利用し、進捗を下に表示します。",
    "Check the configured Incus host and prepare the container image. Progress appears below.": "設定済みの Incus ホストへの接続を確認し、コンテナイメージを準備します。進捗を下に表示します。",
    "Start VM": "VM を起動",
    "Stop VM": "VM を停止",
    "Build image": "イメージをビルド",
    "Image preview": "画像を拡大",
    "Close": "閉じる",
    "Preview unavailable": "プレビューを表示できません",
    "Stop idle": "アイドルを停止",
    Focus: "フォーカス",
    Unfocus: "フォーカス解除",
    Snapshot: "スナップショット",
    Reset: "リセット",
    Delete: "削除",
    "Reset? Docker data is dropped": "リセットしますか？ Docker のデータは消えます",
    "Delete? The folder is kept": "削除しますか？ フォルダは残ります",
    "No project has a sandbox yet. A new project is asked where it runs when its first thread starts.":
      "まだサンドボックスを持つプロジェクトはありません。新しいプロジェクトは最初のスレッドを作るときに実行先を聞かれます。",
    "Recent operations": "最近の操作",
    "Create sandbox": "サンドボックスを作成",
    "Change where it runs": "実行先を変更",
    "Agent sign-in": "エージェントのサインイン",
    "stored key": "保存したキー",
    config: "設定",
    "this Mac's environment": "このコンピューターの環境変数",
    "nothing carried": "引き継ぐものなし",
    "localhost inside reaches this Mac on": "中の localhost からこのコンピューターに届くポート:",
    value: "値",
    "Store key": "キーを保存",
    "No one is seated yet.": "まだ誰も席に着いていません。",
    "Nobody has come or gone yet.": "まだ誰の出入りもありません。",
    "Nothing said yet.": "まだ何も話されていません。",
    "an attempt that failed, and what it said": "失敗した試行と、その内容",
    "all models": "全体",
    "Primary checkout": "プライマリ",
    "Member name for @mentions": "メンションに使う名前",
    Git: "Git",
    Worktrees: "worktree",
    Branches: "ブランチ",
    History: "履歴",
    detached: "デタッチ",
    clean: "変更なし",
    staged: "ステージ済み",
    unstaged: "未ステージ",
    untracked: "未追跡",
    "No commits yet.": "まだコミットがありません。",
    Team: "チーム",
    Changes: "変更",
    Plan: "計画",
    Activity: "アクティビティ",
    Office: "オフィス",
    "at work": "稼働中",
    assistants: "アシスタント",
    "need you": "あなた待ち",
    "rooms open": "稼働中のチーム",
    messages: "メッセージ",
    done: "完了",
    everyone: "全員",
    lead: "リード",
    "The office is quiet. Start a thread to put someone to work.": "オフィスは静かです。スレッドを始めて仕事を任せましょう。",
    "Nobody is here yet.": "まだ誰もいません。",
    "Action required": "対応が必要です",
    "Work completed": "作業が完了しました",
    "Message from Orochi Brain": "Orochi Brain からの連絡",
    "Orochi Brain report notifications": "Orochi Brain の報告を通知",
    "This request is no longer pending.": "この依頼はすでに処理済みです。",
    "Recent notifications": "最近の通知",
    "Unread notifications": "未読の通知",
    "Desktop notifications": "デスクトップ通知",
    "Wait for this many minutes while the desktop is in use": "デスクトップ使用中に待つ時間（分）",
    "Include task details in work notifications": "作業通知にタスクの内容を含める",
    "Work completed notifications": "作業完了の通知",
    "Needs you": "対応が必要",
    Working: "作業中",
    "Team working": "チームが作業中",
    Done: "完了",
    "Nothing here.": "ありません。",
    "Unread only": "未読のみ",
    New: "新着",
    "New messages": "新着メッセージ",
    "Jump to recent": "最新へ",
    "Mark all read": "すべて既読にする",
    "Clear done": "完了をクリア",
    Undo: "元に戻す",
    now: "今",
    "working": "作業中",
    "needs you": "対応が必要",
    "Worked for": "作業時間",
    waited: "開始待ち",
    Skip: "スキップ",
    "files changed": "ファイルを変更",
    "file changed": "ファイルを変更",
    context: "コンテキスト",
    "from the helpers": "補助エージェントから",
    "sub-agent": "サブエージェント",
    designing: "設計",
    partner: "相談役",
    reviewer: "レビュー担当",
    implementer: "実装担当",
    researcher: "調査担当",
    explorer: "調査担当",
    tester: "テスト担当",
    designer: "設計担当",
    architect: "設計担当",
    editor: "編集担当",
    fixer: "修正担当",
    "{n} idle": "待機中 {n}人",
    implementing: "実装",
    reviewing: "レビュー",
    fixing: "修正",
    refactoring: "リファクタリング",
    editing: "編集",
    testing: "テスト",
    discussing: "相談",
    researching: "調査",
    call: "回の呼び出し",
    calls: "回の呼び出し",
    "call inside": "回の呼び出しを内包",
    lines: "行",
    "calls inside": "回の呼び出しを内包",
    "Assigned by {name}": "依頼元 · {name}",
    "Stop all": "すべて停止",
    "is replying…": "が返信中…",
    "No worktrees in this conversation.": "この会話に worktree はありません。",
    "This conversation works in its own worktree.": "この会話は自分の worktree で作業しています。",
    "No helper worktrees in this conversation.": "この会話にヘルパーの worktree はありません。",
    "How the worktrees branched from your tree and came back": "worktree があなたのツリーから分かれ、戻ってきた流れ",
    "Hide flow": "流れを隠す",
    opened: "開始",
    "Show flow": "流れを表示",
    you: "あなた",
    "your tree": "あなたのツリー",
    "waiting for you": "あなたの判断待ち",
    Plan: "計画",
    next: "次",
    seat: "担当",
    trial: "試しのマージ",
    clean: "clean",
    conflicts: "競合",
    resolving: "競合を解消中",
    "apply?": "反映しますか",
    reported: "報告済み",
    open: "作業中",
    applied: "反映済み",
    merged: "マージ済み",
    "pull request": "プルリクエスト",
    "kept as a patch": "パッチとして保存",
    closed: "閉じました",
    apply: "反映",
    Apply: "ツリーに反映",
    Decline: "反映しない",
    file: "ファイル",
    files: "ファイル",
    "no checks": "チェックなし",
    passed: "合格",
    "could not be started": "起動できませんでした",
    overlap: "両側で変更",
    written: "書き込み",
    patch: "パッチ",
    "changed nothing": "変更なし",
    "and {n} more": "ほか {n} 件",
    "Member": "担当",
    "Time": "時間",
    "Result": "結果",
    "Reason": "理由",
    "Changed": "変更したファイル",
    stale: "stale",
    declined: "見送り",
    running: "実行中",
    "Orochi's turn": "Orochi のターン",
    "worktree opened": "worktree 開始",
    "working now": "作業中",
    "merging…": "マージを試しています…",
    from: "依頼元",
    "is read only · this command runs in your working tree": "は読み取り専用です · このコマンドは作業ツリーで実行されます",
    cooling: "待機中",
    Search: "検索",
    primary: "プライマリ",
    "no branch": "ブランチなし",
    "agents in this conversation": "この会話のエージェント",
    conversations: "件の会話",
    Finished: "完了",
    Queued: "待機中",
    Interrupted: "中断",
    Unread: "未読",
    Idle: "アイドル",
    Failed: "失敗",
    default: "既定",
    "Search conversations…": "会話を検索…",
    Files: "ファイル",
    "Search files…": "ファイルを検索",
    Name: "名前",
    Content: "内容",
    "Open in editor": "エディタで開く",
    "Opening…": "開いています…",
    "Agents' browser": "エージェントのブラウザ",
    "Simulator": "シミュレータ",
    "Refresh": "更新",
    "Home": "ホーム",
    "Click and drag the screen to use it. Click it first to type.": "画面をクリック・ドラッグして操作できます。文字を入力するときは先に画面をクリックします。",
    "Looking for simulators…": "シミュレータを探しています…",
    "Starting the stream…": "映像を開始しています…",
    "Could not list simulators.": "シミュレータの一覧を取得できませんでした。",
    "Could not start the simulator stream.": "シミュレータの映像を開始できませんでした。",
    "Could not capture the simulator screen.": "シミュレータの画面を取得できませんでした。",
    "Screenshots · serve-sim is missing": "静止画を更新中 · serve-sim 未導入",
    "Enable live video and input": "ライブ映像と操作を有効にする",
    "The stream ended. Choose Refresh to start it again.": "映像が止まりました。「更新」でもう一度始めます。",
    "No simulator is booted.": "起動中のシミュレータなし",
    "No simulator is booted. An agent boots one when it needs it.": "起動中のシミュレータはありません。エージェントが必要なときに起動します。",
    "not booted": "未起動",
    "in use elsewhere": "ほかで使用中",
    "None in this conversation": "このスレッドの端末なし",
    "No simulator is in use in this conversation. Choose one above to look at it.": "このスレッドのエージェントが使っているシミュレータはありません。ほかの端末は上で選ぶと見られます。",
    Watching: "表示中",
    "An agent's page": "エージェントのページ",
    "No agent has a page open yet.": "ページを開いているエージェントはまだいません。",
    "a blank page": "空のページ",
    "Split view": "画面を分割",
    "Show the side panel": "サイドパネルを表示",
    "Hide the side panel": "サイドパネルを隠す",
    "Join the two sides": "分割をまとめる",
    "Move to the other side": "反対側へ移す",
    "Resize the split": "分割の幅を変える",
    Preview: "プレビュー",
    Browser: "ブラウザ",
    "Only this many browser tabs per conversation": "ブラウザタブは会話ごとにこの数までです",
    "The browser is off. Set `enabled = true` under [browser] in the configuration.": "ブラウザはオフです。設定の [browser] で `enabled = true` にしてください。",
    "Show my browser tabs to a paired phone": "ペアリングしたスマホにブラウザのタブを表示する",
    "Off until you turn it on. A phone is paired with a code shown here, and only the browser tabs are shown, never the conversation. Orochi never changes your network: reach it through Tailscale or an SSH tunnel to this computer.": "オンにするまでは無効です。ここに表示するコードでスマホをペアリングします。表示されるのはブラウザのタブだけで、会話は見えません。Orochi はネットワーク設定を変更しません。Tailscale か SSH トンネルでこのコンピュータに接続してください。",
    "Listen on (loopback, or a Tailscale address)": "待ち受けアドレス（ループバック、または Tailscale のアドレス）",
    "Allow a LAN address, unencrypted: anyone on that network can see what is typed": "LAN のアドレスを暗号化なしで許可する（同じネットワークの誰でも入力内容を見られます）",
    "Listening on": "待ち受け中",
    "Not listening": "待ち受けていません",
    "Pair a phone": "スマホをペアリング",
    "Pair": "ペアリング",
    "Copy": "コピー",
    "Expires in": "有効期限まで",
    "Open this address on the phone, through your Tailscale or tunnel address for this computer if it is not on loopback. It works once.": "このアドレスをスマホで開いてください。ループバックでない場合は、このコンピュータの Tailscale かトンネルのアドレスで開きます。1 回だけ使えます。",
    "No phone is paired.": "ペアリングしたスマホはありません。",
    "connected": "接続中",
    "last used": "最終使用",
    "Revoke": "取り消す",
    "Paired phones": "ペアリング済みのスマホ",
    "The browser engine (orochi-servo) is not installed. Run setup (`orochi setup`) to download it, or build it with `mise run servo`.": "ブラウザエンジン（orochi-servo）が入っていません。`orochi setup` で入れるか、`mise run servo` で作ってください。",
    Forward: "進む",
    Reload: "再読み込み",
    "Refresh account usage": "アカウントの使用量を更新",
    "Refreshing account usage…": "アカウントの使用量を更新中…",
    "Type a web address": "ウェブのアドレスを入力",
    "Search or type a web address": "検索するか、アドレスを入力",
    "Open in a browser tab": "ブラウザタブで開く",
    "Open a conversation to browse": "ブラウザで開くには会話を開いてください",
    "That is not a web address.": "ウェブのアドレスではありません。",
    "too large to preview": "プレビューするには大きすぎます",
    "viewer did not load": "ビューアを読み込めませんでした",
    "could not be read": "読み込めませんでした",
    Chat: "チャット",
    "Close tab": "タブを閉じる",
    "New tab": "新しいタブ",
    "Open in tab": "タブで開く",
    "Filter rows…": "行を絞り込む…",
    row: "行",
    rows: "行",
    columns: "列",
    "Show more": "さらに表示",
    "Nothing to show as a table.": "表にできる内容がありません。",
    "Only the first rows are shown": "先頭の行だけを表示しています",
    Table: "表",
    Tree: "ツリー",
    more: "件",
    Terminal: "ターミナル",
    "File…": "ファイル…",
    "restored — the shell was started again": "復元しました — シェルを新しく起動しました",
    "press Enter to start another": "Enter で新しく起動",
    "no shell could start": "シェルを起動できません",
    "press Enter to try again": "Enter でもう一度",
    "the shell ended": "シェルが終了しました",
    "Only this many terminals per conversation": "ターミナルは会話ごとにこの数までです",
    "no longer kept": "もう保存されていません",
    Previous: "前へ",
    Next: "次へ",
    "Actual size": "実寸",
    "Find a file…": "ファイルを探す…",
    "Tabs are full": "タブがいっぱいです",
    "This file could not be read.": "このファイルは読めませんでした。",
    Reveal: "Finder で表示",
    "Add to message": "メッセージに追加",
    "Copy path": "パスをコピー",
    "Open file": "ファイルを開く",
    "Back to the folder": "フォルダに戻る",
    Widen: "広げる",
    lines: "行",
    "binary or not UTF-8": "バイナリまたは UTF-8 以外",
    "not shown": "は表示していません",
    "changed on disk": "ディスク上で変更されました",
    Reload: "再読み込み",
    Rendered: "表示",
    Source: "ソース",
    "Nothing found.": "見つかりません。",
    "Nothing in this folder.": "このフォルダは空です。",
    "Content search needs a git repository.": "内容の検索には git リポジトリが必要です。",
    "Comment on this line": "この行にコメント",
    "comments waiting": "件のコメントが未送信",
    deleted: "削除済み",
    partial: "一部のみ",
    Rename: "名前を変更",
    Pin: "ピン留め",
    Unpin: "ピン留めを解除",
    "Open in Terminal": "ターミナルで開く",
    "Reveal in Finder": "Finder で表示",
    "Open in your browser": "既定のブラウザで開く",
    "Open in its app": "既定のアプリで開く",
    "Show in Files": "ファイル一覧で表示",
    "Write an email": "メールを書く",
    "Copy address": "アドレスをコピー",
    "Click to choose how to open it": "クリックして開き方を選ぶ",
    "This cannot be shown here": "ここでは表示できません",
    "not there": "見つかりません",
    "Copy ID": "ID をコピー",
    More: "その他",
    "Mark as read": "既読にする",
    "Show conversations": "会話を表示",
    "Hide conversations": "会話をたたむ",
    "Copy branch name": "ブランチ名をコピー",
    "Delete worktree": "worktree を削除",
    "Delete this worktree?": "この worktree を削除しますか？",
    "Every conversation in it, archived ones included, is deleted for good, and the worktree goes with them. Uncommitted changes are kept as a ref and a branch with commits stays, both until conversations that old would be gone.": "アーカイブ済みも含め、この中の会話はすべて完全に削除され、worktree も一緒に消えます。コミットしていない変更は ref として、コミットのあるブランチもそのまま残りますが、どちらも会話の保持期間が過ぎると消えます。",
    "Copy message": "メッセージをコピー",
    "Put in the message box": "入力欄に入れる",
    "Open folder": "フォルダを開く",
    "Open in a tab": "タブで開く",
    "Mention in the message": "メッセージで言及",
    "Close other tabs": "他のタブを閉じる",
    "Keep open": "開いたままにする",
    "Copy issue number": "Issue 番号をコピー",
    "Show commit": "コミットを表示",
    "Copy commit hash": "コミットハッシュをコピー",
    "Copy subject": "件名をコピー",
    Archive: "アーカイブ",
    Unarchive: "アーカイブを解除",
    "Delete conversation": "会話を削除",
    "Where it runs…": "実行先…",
    "Show archived conversations": "アーカイブした会話を表示",
    "Hide project": "プロジェクトを隠す",
    "Delete project": "プロジェクトを削除",
    "stop it first": "先に停止してください",
    "open in a terminal": "ターミナルで開いています",
    "Delete this conversation?": "この会話を削除しますか？",
    "Everything said in it is deleted for good, with its sandbox and a worktree no other conversation works in. What Orochi recorded of its runs goes too.":
      "会話の内容はすべて完全に削除されます。サンドボックスと、ほかの会話が使っていない worktree も一緒に削除します。この会話の実行記録（学習データ）も消えます。",
    "Delete this project?": "このプロジェクトを削除しますか？",
    "{n} conversations are deleted for good. The folder is kept; its sandbox, worktrees and what Orochi remembered and recorded of it go.":
      "{n} 件の会話が完全に削除されます。フォルダは残ります。サンドボックス、worktree、Orochi が覚えていた内容と実行記録（学習データ）は消えます。",
    "Its one conversation is deleted for good. The folder is kept; its sandbox, worktrees and what Orochi remembered and recorded of it go.":
      "1 件の会話が完全に削除されます。フォルダは残ります。サンドボックス、worktree、Orochi が覚えていた内容と実行記録（学習データ）は消えます。",
    "Nothing is in it yet. The folder is kept; its sandbox, worktrees and what Orochi remembered and recorded of it go.":
      "まだ会話はありません。フォルダは残ります。サンドボックス、worktree、Orochi が覚えていた内容と実行記録（学習データ）は消えます。",
    archived: "アーカイブ済み",
    asking: "確認待ち",
    "Add an existing folder…": "既存のフォルダを追加…",
    "Back to templates": "テンプレートに戻る",
    "My templates": "自分のテンプレート",
    "Explore public templates": "公開テンプレートを探す",
    "Search public templates": "公開テンプレートを検索",
    "GitHub template": "GitHubテンプレート",
    "Owned by you": "自分が所有",
    "Shared with you": "組織・共同作業",
    "Popular public templates": "人気の公開テンプレート",
    "Filter your templates": "自分や組織のテンプレートを絞り込む",
    "Loading your GitHub templates…": "GitHubアカウントのテンプレートを取得中…",
    "Sign in to see your GitHub templates.": "自分のテンプレートを表示するには、GitHubにサインインしてください。",
    "Install GitHub CLI to see your templates.": "自分のテンプレートを表示するには、GitHub CLI（gh）が必要です。",
    "There are no templates in your GitHub account yet.": "このGitHubアカウントで使えるテンプレートはまだありません。",
    "You don't own any templates yet.": "自分が所有するテンプレートはまだありません。",
    "Could not load templates from your GitHub account.": "アカウントのテンプレートを読み込めませんでした。",
    "Refresh templates": "テンプレートを再取得",
    "Selected template": "選択中のテンプレート",
    "Private": "非公開",
    "Search by name or paste a GitHub URL": "名前で検索、またはGitHubのURLを貼り付け",
    "Searching GitHub…": "GitHubを検索中…",
    "No templates found. Try another search.": "テンプレートが見つかりません。検索条件を変えてください。",
    "Save in": "保存先",
    "Folder name": "フォルダ名",
    "What do you want to build?": "何を作りたいですか？",
    "Build an app to keep track of books I’ve read.": "読んだ本を記録するアプリを作りたい。",
    "The conversation runs on this computer.": "会話はこのコンピュータで実行されます。",
    "Create and start": "作成して開始",
    "Cloning template…": "テンプレートをクローン中…",
    "Starting conversation…": "会話を開始中…",
    "Use letters, digits, dots, underscores or hyphens for the project folder name.": "フォルダ名には英数字、ピリオド、アンダースコア、ハイフンを使ってください。先頭と末尾にピリオドは使えません。",
    "Waiting for approval": "承認待ち",
    "Project creation queued": "プロジェクトの作成待ち",
    "Preparing the project": "プロジェクトを準備中",
    "Development session started": "開発セッションを開始しました",
    "Suggestion": "提案",
    "Team at work": "チームが作業中",
    "Work finished": "作業が完了しました",
    "Work ended in failure": "作業が失敗で終わりました",
    "Waiting for earlier work": "前の作業の完了を待っています",
    "Waits for": "待っている作業:",
    "Policy for all projects": "全プロジェクトの方針",
    "What its scheduled work may change while nobody is there. Anything it asks beyond this waits for you.": "誰もいない間に、予定した作業が変更してよい範囲です。これを超える操作はあなたの確認を待ちます。",
    "Scheduled work: as in Settings": "予定した作業: 設定どおり",
    "Scheduled work: reads only": "予定した作業: 読み取りのみ",
    "Scheduled work: writes its own folder": "予定した作業: 自分のフォルダに書く",
    "Scheduled work: writes anywhere": "予定した作業: どこにでも書く",
    "What every agent in every project is told holds for all your work": "すべてのプロジェクトのエージェントに、あなたの仕事全体の決まりとして伝えられます",
    "One rule a line. Every agent in every project is shown this before its work, as yours. You can also tell Orochi Brain in words and it writes it here.": "1行に1つの決まりを書きます。すべてのプロジェクトのエージェントが、作業の前にあなたの方針として読みます。Orochi Brain に言葉で伝えても、ここに書かれます。",
    "Saved. Every new agent session in every project starts with it.": "保存しました。すべてのプロジェクトで、新しいエージェントのセッションはこれを読んでから始まります。",
    "Saved. Left out, because it sends outside, skips a check, destroys, takes more rights or reads a secret:": "保存しました。外部への送信・チェックの省略・破壊的な操作・権限の引き上げ・秘密の読み取りにあたるため、次の行は除きました:",
    "team at work": "チームが作業中",
    "asked a question, not answered yet": "質問で止まっています（未回答）",
    "finished": "完了",
    "ended in failure": "失敗で終了",
    "not started yet": "まだ始まっていません",
    "Work stopped": "作業を停止しました",
    "Continued by you": "あなたが引き継ぎました",
    "Project creation declined": "プロジェクトの作成を見送りました",
    "Could not start the project": "プロジェクトを開始できませんでした",
    "Project check": "プロジェクト状況チェック",
    "Every 30 minutes": "30分ごと",
    "Last check": "最終確認",
    "No project changes": "変更なし",
    "Nothing to report": "報告事項なし",
    "Report posted": "報告済み",
    "Checking": "確認中",
    "Check failed": "確認に失敗",
    "Check skipped": "確認を見送り",
    "First check pending": "初回確認待ち",
    "Pause project check": "プロジェクト状況チェックを一時停止",
    "Resume project check": "プロジェクト状況チェックを再開",
    "Open development conversation": "開発の会話を開く",
    "New project": "新しいプロジェクト",
    "Folder not found": "フォルダが見つかりません",
    "The folder was not found. A new thread cannot be made in this project.": "フォルダが見つかりません。このプロジェクトでは新しいスレッドを作れません。",
    "Create in a worktree": "worktree で作成",
    "Made the first time (several minutes)": "初回は作成します（数分かかります）",
    "The first time, the sandbox host is prepared too (several minutes)": "初回はサンドボックス環境の準備もします（数分かかります）",
    "patch kept": "パッチとして保持",
    "trial clean": "試行は問題なし",
    reply: "件の返信",
    replies: "件の返信",
    "last reply": "最終返信",
    "asking you": "あなたに確認中",
    "mentioned you": "あなたにメンション",
    "worktree open": "worktree が開いたまま",
    "trial not applied": "試行が未適用",
    "from a message": "メッセージから",
    "from the merge": "マージから",
    "reports from": "報告:",
    "the helpers": "ヘルパー",
    "continued at": "再開",
    report: "報告",
    "Nothing said in this thread yet.": "このスレッドにはまだ発言がありません。",
    Threads: "スレッド",
    "No thread is running or waiting.": "実行中・対応待ちのスレッドはありません。",
    lead: "リード",
    "everyone in the conversation": "会話の全員",
    "mention to continue": "メンションで再開",
    "{who} mentioned you": "{who} があなたにメンションしました",
    "also send to the channel": "チャンネルにも送信",
    Reply: "返信",
    "Reply in thread…": "スレッドに返信…",
    "Don't allow": "許可しない",
    "Assistant": "アシスタント",
    "Talk to Orochi Brain": "Orochi Brainと話す",
    "Message Orochi Brain…": "Orochi Brainにメッセージ…",
    "Activate Orochi Brain": "Orochi Brainを有効にする",
    "Ask Orochi Brain to check progress, direct a team, or start work in any project.": "進捗の確認、チームへの指示、プロジェクトの立ち上げをOrochi Brainに頼めます。",
    "Could not complete the action": "操作を完了できませんでした",
    "Open project": "プロジェクトを開く",
    "That project is not here any more": "そのプロジェクトはもうありません",
    "In progress": "実行中",
    "Completed": "完了",
    "Declined": "見送り",
    "Schedule routine": "ルーティンを設定",
    "Cancel routine": "ルーティンを削除",
    "Rename agent": "エージェント名を変更",
    "Change agent route": "担当モデルを変更",
    "Start a project team": "プロジェクトチームを起動",
    "Start a project conversation": "プロジェクトの会話を開始",
    "Continue project work": "プロジェクトの作業を続行",
    "Register project folder": "プロジェクトフォルダを登録",
    "Interrupt conversation": "会話を中断",
    "Talk to your assistant": "アシスタントと話す",
    "Your assistant": "あなたのアシスタント",
    "Your assistant leads a team of agents: it brings in the members each job needs and lets them go when the job is done. Talk to it here; ask it to check something every morning and it proposes a routine for you to allow.": "アシスタントは AI エージェントのチームを率います。仕事ごとに必要なメンバーを集め、終われば解散します。ここで話しかけてください。「毎朝〜を確認して」と頼むと予定を提案するので、許可すると始まります。",
    "Turn on my assistant": "アシスタントを有効にする",
    "Ask it anything, or for something every morning: it proposes, you allow.": "何でも聞いてください。「毎朝〜して」と頼めば予定を提案します。許可すると始まります。",
    "Conversation": "会話",
    "Full conversation": "会話の詳細",
    "Stops everything it has scheduled until you resume it": "再開するまで、予定したことをすべて止めます",
    "Nobody is there when it runs: it reads, and asks you before it changes anything.": "誰もいないときに動きます。読み取りだけを行い、何かを変えるときは先にあなたに確認します。",
    "This command runs here with nobody present. The agent it wakes reads, and asks you before it changes anything.": "このコマンドは、誰もいないときにこの Mac で動きます。起こされたエージェントは読み取りだけを行い、何かを変えるときは先にあなたに確認します。",
    "Message {name}": "{name} にメッセージを送信",
    "Write to {name}": "{name} に書く",
    "Run by {name}": "担当: {name}",
    "Proposed routine": "予定の提案",
    "Proposed watch": "監視の提案",
    "Show less": "折りたたむ",
    "Working…": "作業中…",
    "That did not open.": "開けませんでした。",
    "proposed by an agent": "エージェントの提案",
    "Allow": "許可",
    "Proposals an agent may leave waiting per conversation": "1 会話で承認待ちにできる提案の数",
    "Days an unanswered proposal waits": "未回答の提案を残しておく日数",
    "No routines yet. Ask in a conversation — \"every weekday at 8, tell me how CI did\" — and the agent proposes one for you to allow.": "ルーティンはまだありません。会話で「平日の 8 時に CI の結果を教えて」のように頼むと、エージェントが提案し、ここで許可できます。",
    "Residents and routines": "常駐エージェントとルーティン",
    "Notifications": "通知設定",
    "A notification on this Mac": "この Mac の通知",
    "Conversations": "会話",
    "Decline an unanswered question after (minutes)": "未回答の質問を断るまでの時間（分）",
    "Delete this resident with its conversation, its routines and its folder?": "この常駐エージェントを、会話・ルーティン・フォルダごと削除しますか？",
    "Delete this routine?": "このルーティンを削除しますか？",
    "Held in": "保留する時間帯",
    "It has not been due yet.": "まだ実行時刻になっていません。",
    "It runs here with nobody present, so only you can write one.": "誰もいない状態でここで実行されるため、書けるのはあなただけです。",
    "It starts again when a routine is waiting and Orochi is used, or at login if you turn that on in Settings.": "ルーティンが待っていて Orochi を使うと再び起動します。設定でオンにすればログイン時にも起動します。",
    "Keeper": "キーパー",
    "Keeper running": "キーパー稼働中",
    "Keeper stopped": "キーパー停止中",
    "Make resident": "常駐にする",
    "Make routine": "ルーティンを作成",
    "Mark read": "既読にする",
    "Name (optional)": "名前（任意）",
    "New resident": "新しい常駐エージェント",
    "New routine": "新しいルーティン",
    "No residents. A resident is an agent with a folder of its own and notes it keeps between wakes; routines wake it.": "常駐エージェントはいません。常駐エージェントは専用のフォルダと、起動の合間に残すメモを持ち、ルーティンで起こされます。",
    "None. The Orochi phone app registers itself when it pairs and notifications are allowed.": "なし。Orochi のスマホアプリは、ペアリングして通知を許可すると自分で登録します。",
    "Not set. It is kept in the keychain, never in the settings file.": "未設定。キーチェーンに保存され、設定ファイルには書かれません。",
    "Notes": "メモ",
    "Nothing is pushed then; it is sent when they end.": "その間は通知せず、終わってから送ります。",
    "Nothing yet. What routines and residents have to tell you lands here, whether or not it reached your phone.": "まだありません。ルーティンと常駐エージェントからの知らせは、スマホに届いたかどうかに関係なくここに入ります。",
    "Notices": "通知",
    "On your phone (OneSignal)": "スマホへ（OneSignal）",
    "OneSignal app ID": "OneSignal アプリ ID",
    "OneSignal, and Apple or Google, carry what you let them see below.": "OneSignal と Apple / Google は、下で許可した内容を運びます。",
    "Only after I have been away (minutes)": "離席してから（分）経ったときだけ",
    "Open": "開く",
    "Open conversation": "会話を開く",
    "Pause": "一時停止",
    "Push to my phone": "スマホにプッシュ",
    "Quiet hours": "静かな時間帯",
    "REST API key": "REST API キー",
    "Remove": "削除",
    "Remove the key": "キーを削除",
    "Residents": "常駐エージェント",
    "Resume": "再開",
    "Routines": "ルーティン",
    "Routines are off": "ルーティンはオフです",
    "Routines are on": "ルーティンはオンです",
    "Run one the Mac slept through if within (hours)": "Mac がスリープ中に過ぎた予定を実行する範囲（時間以内）",
    "Running": "実行中",
    "Saved.": "保存しました。",
    "Say when, and the next times show here.": "いつ実行するかを書くと、次の実行時刻がここに出ます。",
    "Send a test": "テストを送信",
    "Shortest time between runs (minutes)": "実行間隔の最短（分）",
    "Start at login": "ログイン時に起動",
    "Stopped. It starts when a routine is waiting and Orochi is used.": "停止中。ルーティンが待っていて Orochi を使うと起動します。",
    "That did not work.": "うまくいきませんでした。",
    "That is not a schedule I can read.": "読み取れない時刻の書き方です。",
    "The keeper's state could not be read.": "キーパーの状態を読み取れませんでした。",
    "The previous version is kept beside it as NOTES.md.prev.": "前の版は NOTES.md.prev として隣に残ります。",
    "The resident was not made.": "常駐エージェントを作成できませんでした。",
    "The routine was not made.": "ルーティンを作成できませんでした。",
    "The settings could not be read.": "設定を読み取れませんでした。",
    "This is all it remembers between wakes. You can edit it; it keeps the file in its own folder.": "起動の合間に覚えているのはこれだけです。編集できます。ファイルは専用フォルダに保存されます。",
    "Today": "今日",
    "Tokens per day": "1 日あたりのトークン",
    "Try it": "試す",
    "Used when no Orochi window is open to show it.": "表示できる Orochi のウィンドウが開いていないときに使います。",
    "Wake me for approvals": "承認の確認で通知を鳴らす",
    "Watch a command instead of a time": "時刻ではなくコマンドを監視する",
    "Weighted tokens routines may spend in a day; the rest are skipped until tomorrow.": "ルーティンが 1 日に使える加重トークン数。超えた分は明日までスキップされます。",
    "What OneSignal is shown": "OneSignal に見せる内容",
    "What should it do each time?": "起動のたびに何をしますか？",
    "What to tell me": "知らせる内容",
    "Where it reaches you": "届ける先",
    "Who is it, and what is it for? It is told this at every wake.": "誰で、何のためのものですか？起動のたびに伝えられます。",
    "Who it is": "役割",
    "daily at 08:00 · weekdays at 09:00 · every 2h from 09:00 to 19:00": "daily at 08:00 · weekdays at 09:00 · every 2h from 09:00 to 19:00",
    "gh run list --limit 5": "gh run list --limit 5",
    "how often: 15m, 2h": "間隔: 15m, 2h",
    "macOS will start Orochi's keeper when you log in, so routines run without the app open. Nothing outside your user's Library is changed.": "ログイン時に macOS が Orochi のキーパーを起動するため、アプリを開いていなくてもルーティンが動きます。ユーザーの Library の外は変更されません。",
    "name (lowercase letters, digits, -)": "名前（小文字・数字・-）",
    "phone": "スマホ",
    "set — type to replace": "設定済み — 入力すると置き換えます",
    "skipped": "スキップ",
    "tokens": "トークン",
    "watch": "監視",
    "Routine": "ルーティン",
    "When": "いつ",
    "Next run": "次回",
    "Last run": "前回",
    "Run now": "今すぐ実行",
    "paused": "一時停止中",
    "started": "開始済み",
    "not run yet": "未実行",
    "interrupted": "中断",
    "completed": "完了",
    "queued": "待機中",
    "budget": "予算超過",
    "quota": "クォータ不足",
    "late": "遅れすぎ",
    "gate": "判断で見送り",
    "unchanged": "変化なし",
    "Report": "報告",
    "Mentioned you": "あなたに言及",
    "Problem": "問題",
    "Scheduled": "予約",
    "Budget": "予算",
    "sent": "送信済み",
    "off": "オフ",
    "held for quiet hours": "静かな時間帯のため保留",
    "window was open": "ウィンドウが開いていた",
    "joined an earlier push": "先のプッシュにまとめた",
    "phone not registered": "スマホ未登録",
    "no key": "キーなし",
    "no phone paired": "ペアリング済みのスマホなし",
    "Only the name of the routine": "ルーティン名のみ",
    "The name and the first lines": "名前と冒頭の数行",
    "Everything it says": "すべての内容",
    "Tell me when it mentions me": "自分に言及したとき知らせる",
    "Tell me every time": "毎回知らせる",
    "Never tell me": "知らせない",
    "If the Mac was asleep, run it once": "Mac がスリープ中だったら 1 回だけ実行",
    "If the Mac was asleep, skip it": "Mac がスリープ中だったらスキップ",
  },
};

/// One word, in the window's language.
/// The machine's language, unless one was chosen in Settings.
const LANG = (typeof localStorage !== "undefined" && typeof remembered("lang") === "string" && remembered("lang"))
  || (typeof window !== "undefined" && window.navigator?.language) || "en";
const SAID = WORDS[LANG.slice(0, 2)] || {};
const t = (word) => SAID[word] || word;

/// How long something has been so, the way a list says it: `now`, `3m`, `2h`, `4d`.
function since(at) {
  if (!at) return "";
  const seconds = Math.max(0, Math.round((Date.now() - at) / 1000));
  if (seconds < 60) return t("now");
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m`;
  if (seconds < 86400) return `${Math.floor(seconds / 3600)}h`;
  return `${Math.floor(seconds / 86400)}d`;
}

/// A duration the way the terminal's footer says it: `16s`, `1m 48s`, `2h 5m`.
function span(ms) {
  const seconds = Math.max(0, Math.round(ms / 1000));
  if (seconds < 60) return `${seconds}s`;
  if (seconds < 3600) return `${Math.floor(seconds / 60)}m ${seconds % 60}s`;
  if (seconds < 86400) return `${Math.floor(seconds / 3600)}h ${Math.floor((seconds % 3600) / 60)}m`;
  return `${Math.floor(seconds / 86400)}d ${Math.floor((seconds % 86400) / 3600)}h ${Math.floor((seconds % 3600) / 60)}m`;
}

function hhmm(at) {
  const date = new Date(at);
  return `${String(date.getHours()).padStart(2, "0")}:${String(date.getMinutes()).padStart(2, "0")}`;
}

const MARKS = {
  needs_you: "message",
  working: "loader",
  queued: "clock",
  // Waiting for an agent's limit to lift; the request then goes on by itself.
  held: "clock",
  interrupted: "pause",
  background: "activity",
  // An alert, not a cross: a cross reads as a button that closes something.
  failed: "alert",
  unread: "dot",
  idle: "circle",
};

// Sidebar -------------------------------------------------------------------
// Sections are ordered by name and remember whether they were folded, so the tree the user
// left behind is the tree they come back to.
let renamed = null;
function drawSidebar() {
  const host = el("projects");
  // A name being typed is left alone: its field taken off the page would be left, which keeps
  // the name as far as it had been typed.
  if (state.renaming && renamed === state.renaming && host.querySelectorAll(".rename").length) return;
  renamed = state.renaming;
  const sections = [];
  // Two projects with one name are two folders; the one above each says which.
  const names = new Map();
  const listed = listedProjects();
  for (const { project } of listed) names.set(project.name, (names.get(project.name) || 0) + 1);
  for (const { project, there, others } of listed) {
    // Every conversation under this heading, whichever computer it is on.
    const threads = [...(there ? [] : project.threads), ...others.flatMap((other) => other.project.threads)];
    const key = `closed:${there ? `${there.key}:` : ""}${project.id}`;
    let section = [...host.children].find((one) => one.dataset.project === key);
    if (!section) {
      section = document.createElement("details");
      section.className = "project";
      section.dataset.project = key;
      section.addEventListener("toggle", () => {
        section.open ? state.open.delete(key) : state.open.add(key);
        remember("open", [...state.open]);
      });
    }
    const shown = !state.open.has(key);
    if (section.open !== shown) section.open = shown;

    const summary = document.createElement("summary");
    summary.append(drawn("folder", "icon"));
    if (!there && renaming("project", project.id)) {
      // Typed over in place. A click in the field must not fold the project it is naming.
      const field = renameField(project.name, (name) =>
        call("rename_project", { project: project.id, name }),
      );
      field.addEventListener("click", (event) => {
        event.preventDefault();
        event.stopPropagation?.();
      });
      summary.append(field);
    } else {
      summary.append(text("span", "name", project.name));
    }
    if (project.pinned) summary.append(drawn("pin", "pin"));
    if (names.get(project.name) > 1) {
      const parent = (project.root || "").split("/").filter(Boolean).slice(-2, -1)[0];
      if (parent) summary.append(text("span", "hint", parent));
    }
    // Folded, a project that is only on another computer still says whose it is.
    if (there) summary.append(machineBadge(there));
    const menu = () => (there ? farMenu(project, there) : [
      ...projectMenu(project),
      ...(others.length ? ["sep"] : []),
      ...others.map((other) => farNew(other.project, other.there)),
    ]);
    menuOn(summary, menu);
    const waiting = threads.filter((t) => t.asking > 0).length;
    const busy = threads.filter((t) => t.status === "working").length;
    if (waiting || busy) {
      summary.append(text("span", "count", waiting ? `!${waiting}` : `${busy}`));
    }
    // A thread is started where it will work, as Codex and Orca put it: on the project itself.
    const add = document.createElement("button");
    add.type = "button";
    add.className = "add";
    add.setAttribute("title", `${t("New thread")} · ${project.name}`);
    add.setAttribute("aria-label", `${t("New thread")} · ${project.name}`);
    add.append(drawn("plus", "icon"));
    add.addEventListener("click", (event) => {
      // Inside a <summary>, a click would also fold the project it asked to add to.
      event.preventDefault();
      event.stopPropagation?.();
      if (there) void startThere(project, there);
      else startIn(project.root, false, true);
    });
    if (!there && project.github && !project.missing) {
      const issues = document.createElement("button");
      issues.type = "button";
      issues.className = "add issues";
      issues.setAttribute("title", `${t("Issues")} · ${project.github}`);
      issues.setAttribute("aria-label", `${t("Issues")} · ${project.github}`);
      issues.append(drawn("circle-dot", "icon"));
      issues.addEventListener("click", (event) => {
        event.preventDefault();
        event.stopPropagation?.();
        openIssues(project);
      });
      summary.append(issues);
    }
    // The same menu a right-click opens, for whoever has no right button or did not think of it.
    const more = document.createElement("button");
    more.type = "button";
    more.className = "more";
    more.setAttribute("title", `${t("More")} · ${project.name}`);
    more.setAttribute("aria-label", `${t("More")} · ${project.name}`);
    more.setAttribute("aria-haspopup", "menu");
    more.append(drawn("ellipsis", "icon"));
    more.addEventListener("click", (event) => {
      event.preventDefault();
      event.stopPropagation?.();
      const box = more.getBoundingClientRect?.() || {};
      openMenu({ clientX: box.left ?? event.clientX, clientY: box.bottom ?? event.clientY }, menu());
    });
    summary.append(more);
    summary.append(add);
    const parts = [{ key: "", sign: JSON.stringify([project, there, others]), node: summary }];

    const cards = (of, at = null) => {
      const { threads: _, ...itself } = of;
      for (const [checkout, showFolder] of checkoutsOf(of)) {
        parts.push({
          key: `${at?.key || ""}\n${checkout.cwd}`,
          sign: JSON.stringify([itself, checkout, at]),
          node: place(of, checkout, showFolder, at),
        });
      }
    };
    if (!there) cards(project);
    for (const other of others) cards(other.project, other.there);
    settle(section, parts);
    sections.push(section);
  }
  arrange(host, sections);
}

/// Where each conversation works: a card per checkout, as Orca draws a worktree, so work
/// running side by side in one project reads as one place with several conversations.
function checkoutsOf(project) {
  const places = new Map();
  for (const thread of project.threads) {
    const key = thread.cwd || project.root;
    if (!places.has(key)) places.set(key, []);
    places.get(key).push(thread);
  }
  // The primary checkout is always there, with or without a conversation in it: it is where a
  // thread starts from the project's own plus, and a project is not an empty heading.
  const ordered = new Map();
  if (![...places.values()].some((threads) => threads.some((th) => !th.worktree))) {
    ordered.set(project.root, []);
  }
  for (const [cwd, threads] of places) ordered.set(cwd, threads);
  const branchCounts = new Map();
  const checkouts = Array.from(ordered, ([cwd, threads]) => {
    // The primary checkout is named by the branch it is on now, which `git` reads each time;
    // a conversation's branch is only what it was when that conversation began, and is all
    // there is to say once the folder is gone.
    const primary = cwd === project.root && !threads.some((th) => th.worktree);
    const now = (primary && !project.missing) || !threads[0];
    const branch = (now ? project.branch : threads[0].branch) || "";
    branchCounts.set(branch, (branchCounts.get(branch) ?? 0) + 1);
    return { cwd, threads, branch };
  });
  return checkouts.map((checkout) => [checkout, checkout.cwd !== project.root &&
    (!checkout.branch || branchCounts.get(checkout.branch) > 1)]);
}

/// The projects as the list has them: this computer's, each with the same repository on another
/// computer under it, then what only another computer has. The same repository is the same GitHub
/// name, never the same folder name, which two unrelated projects can share.
function listedProjects() {
  const repository = (project) => (project.github || "").toLowerCase();
  const listed = state.navigationProjects.map((project) => ({ project, there: null, others: [] }));
  for (const peer of machines.known) {
    const there = machines.at.get(peer.key);
    if (!there?.read) continue;
    const far = { key: peer.key, name: peer.name, live: there.live, tasks: there.tasks, error: there.error };
    for (const project of there.navigation) {
      const same = repository(project) && listed.find((row) => repository(row.project) === repository(project));
      if (same) same.others.push({ project, there: far });
      else listed.push({ project, there: far, others: [{ project, there: far }] });
    }
  }
  return listed;
}

function machineBadge(there) {
  const badge = text("span", "badge machine-badge", there.name);
  badge.setAttribute("title", there.error ? peerSaid(there.error) : t("On {name}").replace("{name}", there.name));
  return badge;
}

const openThere = (there, thread = null) => call("peer_open", { key: there.key, thread });

/// A conversation made on the other computer, in the place that project uses there, and opened
/// in that computer's window.
async function startThere(project, there) {
  try {
    const id = await native("peer_call", { key: there.key, command: "new_thread", args: { root: project.root } });
    if (id) await openThere(there, id);
  } catch (error) {
    report(peerSaid(error));
  }
}

const farNew = (project, there) => ({
  key: `new-${there.key}`, label: t("New thread on {name}").replace("{name}", there.name), icon: "plus",
  disabled: Boolean(there.error) || project.missing, run: () => startThere(project, there),
});
const farMenu = (project, there, thread = null) => [
  { key: "open", label: "Open", icon: "message", run: () => openThere(there, thread) },
  farNew(project, there),
];

call("agent_icons", {}).then((icons) => {
  state.icons = icons || {};
  drawSidebar();
});

/// What each mark means, for the one hovered.
const STATES = {
  needs_you: "Needs you",
  working: "Working",
  background: "Team working",
  queued: "Queued",
  held: "Waiting for a limit to lift",
  interrupted: "Interrupted",
  failed: "Failed",
  unread: "Unread",
  idle: "Idle",
};

/// Who is working, drawn as the agent it is: Orochi runs several, and which one took a
/// conversation is the first thing to tell apart. A letter on the provider's colour rather than
/// a vendor's logo, which is theirs to draw.
const BRANDS = new Set(["anthropic", "openai", "google", "qwen", "deepseek", "meta", "mistral", "xai", "nvidia"]);
// opencode and its kind are one agent in front of many makers: the mark follows the model.
const MODEL_BRANDS = [[/qwen|qwq/i, "qwen"], [/claude/i, "anthropic"], [/gpt|\bo[134]\b/i, "openai"], [/gemini|gemma/i, "google"], [/deepseek/i, "deepseek"], [/llama/i, "meta"], [/mistral|mixtral|codestral|devstral|magistral/i, "mistral"], [/grok/i, "xai"], [/nemotron/i, "nvidia"]];
function brandOf(provider, model) {
  if (provider === "muse-code") return "meta";
  if (provider === "deepseek-harness") return "deepseek";
  if (BRANDS.has(provider)) return provider;
  return MODEL_BRANDS.find(([pattern]) => pattern.test(model || ""))?.[1] || "";
}
const FACES = { anthropic: "C", openai: "O", google: "G" };
function face(agent, provider, model) {
  const node = text("span", "face", "");
  if (!agent) {
    node.dataset.provider = "none";
    return node;
  }
  node.dataset.provider = provider || "other";
  node.setAttribute("title", agent);
  // The vendor's own icon where its app is installed here; a letter on its colour otherwise.
  const brand = brandOf(provider, model);
  const icon = brand ? `vendor/brands/${brand}.svg` : state.icons?.[provider];
  if (brand) node.dataset.provider = brand;
  if (icon) {
    const image = carried(`face\n${icon}\n${agent}`, () => {
      const made = document.createElement("img");
      made.setAttribute("src", icon);
      made.setAttribute("alt", agent);
      return made;
    });
    node.dataset.icon = "vendor";
    node.append(image);
  } else {
    node.textContent = FACES[provider] || agent.slice(0, 1).toUpperCase();
  }
  return node;
}

/// The agents inside one conversation. Orochi routinely runs several in one — a lead, a seat
/// beside it, helpers, a design step on one model and its implementation on another — so a
/// conversation is a place with members, not a row with an owner.
function members(thread) {
  if (thread.agents?.length) return thread.agents;
  return thread.agent
    ? [{ role: "", agent: thread.agent, provider: thread.provider, model: "", seats: 1, live: 0, lead: true, background: false, last_at: 0 }]
    : [];
}

/// Open by default where there is something to watch: the conversation in view, or one with
/// agents working now. A person's own choice, either way, sticks.
function expanded(thread) {
  if (state.expanded.has(thread.id)) return state.expanded.get(thread.id);
  return thread.id === state.thread || members(thread).some((m) => m.live > 0);
}

/// What a lead is doing under the name it keeps: a turn's lead seat is named for that turn's
/// work, and shown alone that name read as somebody else.
const DUTIES = {
  design: "designing", architect: "designing", implement: "implementing", implementer: "implementing",
  review: "reviewing", reviewer: "reviewing", fixer: "fixing", refactorer: "refactoring",
  editor: "editing", tester: "testing", facilitator: "discussing", researcher: "researching",
};
function duty(role) {
  const key = lowered(role);
  return !key || key === "lead" ? "" : DUTIES[key] ? t(DUTIES[key]) : role;
}

/// Who the sidebar lists for a conversation: one row a name, by the names the chat uses. The
/// lead is one person whatever its turns were for, and a member that ran on several models is
/// still that member, shown on the one it ran on last.
function crew(thread) {
  const led = members(thread).filter((m) => m.lead).reduce((n, m) => n + m.seats, 0);
  return staff(thread).map((m) => (m.lead ? { ...m, seats: led } : m));
}

/// One entry a name: a member that ran on several models is still that member, on the one it is
/// working on now, else the one it ran on last.
function byName(all) {
  const rows = new Map();
  for (const m of all) {
    const key = lowered(m.role || m.agent);
    const had = rows.get(key);
    const newest = !had || m.live > had.live || (m.live === had.live && m.last_at > had.last_at) ? m : had;
    rows.set(key, { ...newest, seats: (had?.seats || 0) + m.seats, live: (had?.live || 0) + m.live });
  }
  return [...rows.values()];
}

/// The members with nothing to do now, in one line: how many and who, opened by a press.
function restingRow(thread, resting, open, toggle) {
  const row = text("button", "member resting");
  row.type = "button";
  row.setAttribute("aria-expanded", String(open));
  row.append(drawn(open ? "chevron-down" : "chevron-right", "state"));
  row.append(text("span", "role", open ? t("Show less") : t("{n} idle").replace("{n}", resting.length)));
  const who = resting.map((m) => labelIn(thread, m.role || m.agent, m.org_role)).join(", ");
  row.setAttribute("title", who);
  if (!open) row.append(text("span", "model", who));
  row.addEventListener("click", (event) => {
    event.stopPropagation?.();
    toggle();
  });
  return row;
}

/// The seat a sidebar row stands for, where it is working.
const seatOf = (thread, used, live = state.live) => live.find((s) =>
  s.thread_id === thread.id && (used.lead ? s.lead : !s.lead && s.role === used.role));

/// One member: what it is doing if it is working, else when it last took a seat.
function member(thread, used, live) {
  const row = text("div", "member");
  row.dataset.live = String(used.live > 0);
  row.append(drawn(used.live > 0 ? "loader" : "dot", "state"));
  row.append(face(used.agent, used.provider, used.model));
  const key = used.lead ? "lead" : used.role || used.agent;
  const given = givenIn(thread, key);
  const role = roleLabel(key, used.org_role);
  row.append(text("span", "role", given || role));
  if (given) row.append(text("span", "duty", role));
  row.setAttribute("title", labelIn(thread, key, used.org_role));
  const work = used.lead ? duty(used.role) : "";
  if (work) row.append(text("span", "duty", work));
  row.append(text("span", "model", [used.agent, used.model].filter(Boolean).join(" · ")));
  const seat = seatOf(thread, used, live);
  const what = doingNow(seat) || seat?.title;
  if (used.live > 0 && what) row.append(text("span", "doing", what));
  if (used.seats > 1) row.append(text("span", "times", `×${used.seats}`));
  row.append(text("span", "since", since(used.live > 0 ? seat?.started_at : used.last_at)));
  return row;
}

/// The agents a seat's own CLI is running inside its tool calls right now (Claude Code's
/// `Task`): one row each, under the seat's, as the seat's rows sit under the conversation's.
function tasksOf(live, tasks = state.tasks) {
  return live ? tasks.filter((task) => task.seat_id === live.seat_id) : [];
}

/// One such agent: what it was asked to do, the call it is making, and for how long.
function task(item) {
  const row = text("div", "member task");
  row.dataset.live = "true";
  row.append(drawn("loader", "state"));
  row.append(text("span", "role", t("sub-agent")));
  if (item.title) row.append(text("span", "doing", item.title.replace(/^Task:\s*/, "")));
  if (item.doing) row.append(text("span", "model", item.doing.split("\n")[0]));
  else if (item.calls > 0) row.append(text("span", "times", `${item.calls} ${t(item.calls === 1 ? "call" : "calls")}`));
  row.append(text("span", "since", since(item.started_at)));
  return row;
}

/// One checkout's card: its branch, and the conversations working in it — or, folded, one
/// mark each.
/// `there` is the other computer the checkout is on, or null for this one.
function place(project, { cwd, threads, branch }, showFolder, there = null) {
  const key = `fold:${there ? `${there.key}:` : ""}${project.id}:${cwd}`;
  const folded = state.open.has(key);
  const card = text("div", "place");
  // The primary checkout is where the project's own folder is looked at, a conversation or not.
  const primary = !threads.some((th) => th.worktree) && cwd === project.root;
  const here = !there && primary && state.workspace?.project === project.id;
  if (there) {
    card.dataset.machine = there.key;
    card.dataset.away = String(Boolean(there.error));
  }
  card.dataset.current = String(here || !there && threads.some((t) => t.id === state.thread));
  const head = document.createElement("button");
  head.type = "button";
  head.className = "place-head";
  const live = threads.some((t) => ["working", "background", "needs_you"].includes(t.status));
  head.append(text("span", live ? "dot live" : "dot", ""));
  const folder = showFolder ? cwd.split(/[\\/]/).filter(Boolean).pop() || cwd : "";
  head.setAttribute("title", `${branch || t("no branch")}\n${there ? `${there.name}: ` : ""}${cwd}`);
  // Another computer's name comes first and whole; it is the branch that gives way.
  head.append(there ? machineBadge(there) : drawn("git-branch", "icon"));
  head.append(text("span", "name", branch || folder || t("no branch")));
  if (!there && !threads[0]?.worktree) head.append(text("span", "badge", t("primary")));
  if (branch && folder) head.append(text("span", "checkout-folder", folder));
  head.append(text("span", "tally", String(threads.length)));
  const fold = drawn(folded ? "chevron-right" : "chevron-down", "fold");
  head.append(fold);
  const toggle = () => {
    folded ? state.open.delete(key) : state.open.add(key);
    remember("open", [...state.open]);
    drawSidebar();
  };
  if (primary && !PEER && !there) {
    // The card opens the checkout; folding the conversations under it is the arrow's.
    head.addEventListener("click", () => openWorkspace(project));
    fold.addEventListener("click", (event) => {
      event.stopPropagation();
      toggle();
    });
  } else {
    head.addEventListener("click", toggle);
  }
  const checkout = { cwd, threads, branch };
  const menu = () => (there ? farMenu(project, there) : placeMenu(project, checkout, { primary, folded, toggle }));
  menuOn(head, menu);
  card.append(head);
  if (folded) {
    // Folded, one line: who has worked here, and only what needs looking at.
    const marks = text("button", "marks");
    marks.type = "button";
    const seen = new Map();
    for (const thread of threads) {
      for (const used of members(thread)) seen.set(`${used.agent}/${used.provider}`, used);
    }
    const agents = text("span", "faces");
    for (const used of [...seen.values()].slice(0, 3)) agents.append(face(used.agent, used.provider, used.model));
    marks.append(agents);
    marks.append(text("span", "more", `${threads.length} ${t("conversations")}`));
    const count = (status) => threads.filter((th) => th.status === status).length;
    for (const status of ["needs_you", "working", "background", "held"]) {
      if (count(status)) {
        const flag = drawn(MARKS[status], "state");
        flag.dataset.status = status;
        marks.append(flag);
      }
    }
    marks.addEventListener("click", () => threads[0] && (there ? openThere(there, threads[0].id) : select(threads[0].id)));
    menuOn(marks, menu);
    card.append(marks);
    return card;
  }
  for (const thread of threads) {
    if (!there && renaming("thread", thread.id)) {
      // A field cannot sit inside a button, so the row is the field while the name is typed.
      const row = text("div", "renaming");
      row.append(drawn(MARKS[thread.status] || "circle", "state"));
      row.append(
        renameField(thread.title, (title) => call("rename_thread", { thread: thread.id, title })),
      );
      card.append(row);
      continue;
    }
    const row = document.createElement("button");
    row.className = "thread";
    row.dataset.status = thread.status;
    if (thread.archived) row.dataset.archived = "true";
    row.setAttribute("aria-current", String(!there && thread.id === state.thread));
    const mark = drawn(MARKS[thread.status] || "circle", "state");
    mark.setAttribute("title", t(STATES[thread.status] || thread.status));
    row.append(mark);
    // Something the person was mentioned in and has not seen: above the unread marker.
    if (thread.mentions > 0) {
      const at = text("span", "at-mark", "@");
      at.setAttribute("title", t("mentioned you"));
      row.append(at);
    }
    const team = crew(thread);
    // One agent is the conversation's own mark; several are listed under it instead, and the
    // row keeps its width for the title.
    if (team.length <= 1) row.append(face(team[0]?.agent, team[0]?.provider, team[0]?.model));
    const line = text("span", "line");
    line.append(text("span", "name", thread.title || t("New conversation")));
    // What the lead is doing right now, while it is doing it: `title - Bash: curl …`.
    if (thread.doing) line.append(text("span", "doing", ` - ${thread.doing.split("\n")[0]}`));
    row.append(line);
    if (thread.unread_notifications > 0) {
      const bell = drawn("bell", "notification-bell");
      bell.setAttribute("title", t("Unread notifications"));
      row.append(bell);
    }
    if (thread.pinned) row.append(drawn("pin", "pin"));
    if (thread.archived) {
      const put = drawn("archive", "pin");
      put.setAttribute("title", t("archived"));
      row.append(put);
    }
    menuOn(row, () => (there ? farMenu(project, there, thread.id) : threadMenu(project, thread)));
    if (thread.status === "working" && thread.seats > 1) {
      row.append(text("span", "seats", `${thread.seats}`));
    }
    if (thread.terminal) row.append(drawn("terminal", "term"));
    const { live: seats, tasks } = there || state;
    const running = tasks.some((item) => item.thread_id === thread.id);
    const open = (team.length > 1 || running) && expanded(thread);
    if (team.length > 1 || running) {
      const working = team.filter((m) => m.live > 0).length;
      const chip = text("span", "members");
      chip.dataset.open = String(open);
      chip.append(text("span", null, working ? `${working}/${team.length}` : `${team.length}`));
      chip.append(drawn(open ? "chevron-down" : "chevron-right", "fold"));
      chip.setAttribute("title", t("agents in this conversation"));
      chip.addEventListener("click", (event) => {
        event.stopPropagation?.();
        state.expanded.set(thread.id, !open);
        drawSidebar();
      });
      row.append(chip);
    }
    row.append(text("span", "since", since(thread.running_since || thread.updated_at)));
    row.addEventListener("click", () => (there ? openThere(there, thread.id) : select(thread.id)));
    card.append(row);
    if (open) {
      const list = text("div", "team");
      // The lead and whoever is working; the rest are one line until asked for.
      const resting = team.filter((m) => !m.lead && !(m.live > 0));
      const folds = resting.length > 1;
      const key = `resting:${thread.id}`;
      const all = !folds || state.expanded.get(key) === true;
      for (const used of all ? team : team.filter((m) => !resting.includes(m))) {
        list.append(member(thread, used, seats));
        const live = seatOf(thread, used, seats);
        for (const item of tasksOf(live, tasks)) list.append(task(item));
      }
      if (folds) list.append(restingRow(thread, resting, all, () => {
        state.expanded.set(key, !all);
        drawSidebar();
      }));
      card.append(list);
    }
  }
  return card;
}

// Context menu --------------------------------------------------------------
// Right-click on a conversation or a project, as Claude Code's and Codex's sidebars have.
// Every verb here is a row changed — a name, a pin, an archive date — and the list redraws
// from the view; the ones that cannot be undone ask first, and nothing else does.
//
// Everything in the window that is a thing (a checkout, a tab, a file, a message, an issue, a
// commit) answers a right-click with what can be done with it, through `menuOn`. Where nothing
// does, the webview's own menu is shown only where it is of use — a field being typed in, text
// that is selected, a picture — and nowhere else, since there it offers "Reload".

/// A right-click on `node` opens what `items(event)` lists. Selected text keeps the system's
/// menu when `selectable` says the node is something read: Copy and Look Up are what is wanted.
function menuOn(node, items, { selectable = false } = {}) {
  node.addEventListener("contextmenu", (event) => {
    if (selectable && selecting()) return;
    const list = (items(event) || []).filter(Boolean);
    if (!list.length) return;
    event.preventDefault();
    event.stopPropagation?.();
    openMenu(event, list);
  });
}

const selecting = () => Boolean(String(window.getSelection?.() ?? "").trim());

/// Whether the webview's own menu is the right one for where the pointer is.
function systemMenu(target) {
  if (selecting()) return true;
  const hit = target?.closest?.("input, textarea, [contenteditable], img, video, audio, .xterm");
  return Boolean(hit);
}

/// The thread a row somewhere else in the window stands for, with its project, as the sidebar
/// has them: the office, Activity and search all draw the same conversations.
function sidebarThread(id) {
  for (const project of state.projects) {
    const thread = project.threads.find((th) => th.id === id);
    if (thread) return { project, thread };
  }
  return null;
}
const threadMenuFor = (id) => {
  const found = sidebarThread(id);
  return found ? threadMenu(found.project, found.thread) : [];
};

const renaming = (kind, id) => state.renaming?.kind === kind && state.renaming?.id === id;

/// The name, typed over where it is shown. Enter keeps it, Esc puts the old one back, and
/// leaving the field keeps it too, as a filename does in the Finder.
function renameField(current, save) {
  const field = document.createElement("input");
  field.className = "rename";
  field.type = "text";
  field.value = current;
  field.setAttribute("aria-label", t("Rename"));
  let done = false;
  const finish = async (keep) => {
    if (done) return;
    done = true;
    state.renaming = null;
    const name = field.value.trim();
    if (keep && name && name !== current) await save(name);
    await refresh(false);
  };
  field.addEventListener("keydown", (event) => {
    event.stopPropagation?.();
    if (event.key === "Enter") {
      event.preventDefault?.();
      finish(true);
    } else if (event.key === "Escape") {
      event.preventDefault?.();
      finish(false);
    }
  });
  field.addEventListener("blur", () => finish(true));
  // Focused once it is on the page; the row it replaces is drawn in the same pass.
  setTimeout(() => {
    field.focus?.();
    field.select?.();
  }, 0);
  return field;
}

function closeMenu() {
  const menu = el("context-menu");
  if (menu.hidden) return;
  menu.hidden = true;
  menu.replaceChildren();
}

/// Draws `items` where the pointer is. An item is `{ label, icon, run, danger, disabled,
/// hint, on }`, `{ head }` (what the menu is about) or `"sep"`; `on` is a tick, for a setting shown as a menu line.
function openMenu(event, items) {
  closeMenu();
  // Another computer's window leaves out what only that computer can do, and the line such an
  // item would have left with nothing on one side of it.
  if (PEER) {
    items = items
      .filter((item) => !item.local)
      .filter((item, i, all) => item !== "sep" || (i > 0 && i < all.length - 1 && all[i - 1] !== "sep"));
  }
  const menu = el("context-menu");
  for (const item of items) {
    if (item === "sep") {
      menu.append(text("div", "sep"));
      continue;
    }
    if (item.head) {
      menu.append(text("div", "head", item.head));
      continue;
    }
    const row = document.createElement("button");
    row.type = "button";
    row.setAttribute("role", "menuitem");
    if (item.danger) row.className = "danger";
    if (item.disabled) row.disabled = true;
    row.dataset.action = item.key;
    row.append(drawn(item.icon || "circle", "icon"));
    row.append(text("span", "name", t(item.label)));
    if (item.on) row.append(drawn("check", "tick"));
    if (item.hint) row.append(text("span", "hint", t(item.hint)));
    row.addEventListener("click", (clicked) => {
      clicked.stopPropagation?.();
      if (item.disabled) return;
      closeMenu();
      item.run();
    });
    menu.append(row);
  }
  menu.hidden = false;
  // At the pointer, and kept inside the window: a menu opened near the bottom edge opens
  // upward rather than being cut off.
  const x = event.clientX ?? 0;
  const y = event.clientY ?? 0;
  const width = menu.offsetWidth || 0;
  const height = menu.offsetHeight || 0;
  const maxX = (window.innerWidth || Infinity) - width - 8;
  const maxY = (window.innerHeight || Infinity) - height - 8;
  menu.style.setProperty("left", `${Math.max(8, Math.min(x, maxX))}px`);
  menu.style.setProperty("top", `${Math.max(8, Math.min(y, maxY))}px`);
  [...menu.querySelectorAll("button")].find((b) => !b.disabled)?.focus?.();
}

/// The one question asked before something is gone for good. Resolves true only if the
/// red button was pressed; Esc, the backdrop and Cancel all mean no.
function ask({ title, body, verb }) {
  const dialog = el("confirm");
  el("confirm-title").textContent = title;
  el("confirm-body").textContent = body;
  el("confirm-cancel").textContent = t("Cancel");
  el("confirm-go").textContent = verb;
  return new Promise((resolve) => {
    let settled = false;
    const finish = (value) => {
      if (settled) return;
      settled = true;
      el("confirm-cancel").removeEventListener("click", no);
      el("confirm-go").removeEventListener("click", yes);
      dialog.removeEventListener("close", no);
      if (dialog.open) dialog.close();
      resolve(value);
    };
    const no = () => finish(false);
    const yes = () => finish(true);
    el("confirm-cancel").addEventListener("click", no);
    el("confirm-go").addEventListener("click", yes);
    dialog.addEventListener("close", no);
    dialog.showModal();
    el("confirm-cancel").focus?.();
  });
}

/// A name asked for in the same dialog: the name typed, or null when it was let go.
function askName({ title, value = "", verb }) {
  const input = document.createElement("input");
  input.type = "text";
  input.value = value;
  input.className = "confirm-input";
  input.setAttribute("aria-label", title);
  const go = el("confirm-go");
  go.className = "primary";
  const asked = ask({ title, body: "", verb });
  el("confirm-body").replaceChildren(input);
  input.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.isComposing) {
      event.preventDefault();
      press(go);
    }
  });
  input.focus?.();
  // A file's name is offered with its stem selected, as Finder does.
  const dot = value.lastIndexOf(".");
  input.setSelectionRange?.(value.lastIndexOf("/") + 1, dot > value.lastIndexOf("/") + 1 ? dot : value.length);
  return asked.then((yes) => {
    go.className = "danger";
    el("confirm-body").replaceChildren();
    return yes ? input.value.trim() || null : null;
  });
}

/// A new file or folder in the conversation's folder, or a new name for one: the person's own
/// doing, asked by name and refused by the core where it would land outside or on another.
async function makeEntry(thread, within, folder) {
  const name = await askName({ title: t(folder ? "New folder" : "New file"), value: within ? `${within}/` : "", verb: t("Create") });
  if (!name) return;
  const path = name.replace(/^\/+|\/+$/g, "");
  const failed = await invoke("tree_create", { thread, path, folder }).then(() => null, (error) => String(error));
  if (failed) return report(failed);
  if (state.tree?.thread === thread) await drawFiles(true);
  if (!folder && tabs.thread === thread) openFileTab(path);
}
async function renameEntry(thread, path) {
  const to = await askName({ title: t("Rename"), value: path, verb: t("Rename") });
  if (!to || to === path) return;
  const failed = await invoke("tree_rename", { thread, from: path, to }).then(() => null, (error) => String(error));
  if (failed) return report(failed);
  // An open tab follows its file to the new name, with what was typed in it.
  for (const id of tabs.thread === thread ? tabs.order : []) {
    const tab = tabs.tabs[id];
    if (tab?.kind !== "file" || tab.path !== path) continue;
    const kept = buffers.get(bufferKey(thread, path));
    if (kept) {
      buffers.delete(bufferKey(thread, path));
      buffers.set(bufferKey(thread, to), kept);
    }
    tab.path = to;
    persistTabs();
    drawTabs();
    const panel = tabs.panels.get(id);
    if (panel) drawFileTab(id, panel, false);
  }
  if (state.tree?.thread === thread) await drawFiles(true);
}

const copyText = (value) => window.navigator?.clipboard?.writeText?.(value);

/// What the window itself held for conversations that are gone for good: a shell or a page
/// left open in one of their tabs, which nothing would ever close, and everything it remembered
/// under their names. `project` is given when the project went with them, `cwd` when a
/// checkout's card did.
function forget(threads, { project = null, cwd = null } = {}) {
  const drop = (key) => {
    try {
      localStorage.removeItem(key);
    } catch {
      // Nothing was stored where nothing can be.
    }
  };
  const ids = project ? [...threads, `ws:${project.id}`] : threads;
  for (const id of ids) {
    for (const [key, entry] of [...shells]) {
      if (!key.startsWith(`${id}:`)) continue;
      shells.delete(key);
      if (entry.sid) quietly("term_close", { id: entry.sid });
      entry.term?.dispose?.();
      entry.host?.remove?.();
    }
    for (const [key, entry] of [...browsers]) {
      if (!key.startsWith(`${id}:`)) continue;
      entry.alive = false;
      entry.stop?.();
      browsers.delete(key);
      viewCall(entry.thread, key.slice(id.length + 1), "view_close");
    }
    if (tabs.thread === id) {
      // Its tabs are on screen: taken down here, so nothing writes them back under its name.
      for (const panel of tabs.panels.values()) panel.remove();
      for (const panel of tabs.panels.values()) dropEditor(panel);
      tabs.panels.clear();
      tabs.thread = null;
    }
    drop(`tabs:${id}`);
    drop(`tree:${id}`);
    state.expanded.delete(id);
    state.cleared.delete(id);
  }
  remember("cleared", [...state.cleared]);
  const folds = [...state.open].filter((key) =>
    project
      ? key === `closed:${project.id}` || key.startsWith(`fold:${project.id}:`)
      : cwd && key.endsWith(`:${cwd}`) && key.startsWith("fold:"),
  );
  for (const key of folds) state.open.delete(key);
  if (folds.length) remember("open", [...state.open]);
  if (project) {
    const places = lastPlaces();
    if (project.root in places) {
      delete places[project.root];
      remember("spawn", places);
    }
    if (remembered("lastProject") === project.root) drop("lastProject");
  }
}

/// Something the list showed is gone or put away: the conversation in view moves on to the
/// next one rather than staying on a thread the list no longer has.
async function moveOn(ids) {
  if (ids.includes(state.thread)) state.thread = null;
  await refresh(true);
}

function threadMenu(project, thread) {
  // A turn still running, or a terminal sitting in the thread, holds it: deleting it under
  // them is refused by the core, so the line says why instead of failing afterwards.
  const held = ["working", "needs_you", "queued", "background", "held"].includes(thread.status);
  const running = ["working", "needs_you", "background", "held"].includes(thread.status);
  return [
    {
      key: "rename", label: "Rename", icon: "pencil",
      run: () => {
        state.renaming = { kind: "thread", id: thread.id };
        drawSidebar();
      },
    },
    {
      key: "pin", label: thread.pinned ? "Unpin" : "Pin", icon: thread.pinned ? "pin-off" : "pin",
      run: async () => {
        await call("pin_thread", { thread: thread.id, pinned: !thread.pinned });
        await refresh(false);
      },
    },
    ...(thread.unread > 0
      ? [{
          key: "read", label: "Mark as read", icon: "check",
          run: async () => {
            await call("seen", { thread: thread.id });
            await refresh(false);
          },
        }]
      : []),
    "sep",
    {
      local: true, key: "terminal", label: "Open in Terminal", icon: "terminal",
      run: () => call("open_terminal", { thread: thread.id }),
    },
    {
      local: true, key: "reveal", label: "Reveal in Finder", icon: "folder-open",
      run: () => call("open_folder", { root: thread.cwd || project.root }),
    },
    { key: "copy", label: "Copy ID", icon: "copy", run: () => copyText(thread.id) },
    "sep",
    // Esc for the turn in hand; helpers that outlived their turn are stopped as the Activity
    // screen stops them.
    ...(running
      ? [{
          key: "stop", label: thread.status === "held" ? "Cancel wait" : "Stop", icon: "square",
          run: () =>
            thread.status === "background"
              ? call("stop_seat", { thread: thread.id, seat: null })
              : stopThread(thread.id, thread),
        }]
      : []),
    {
      key: "archive",
      label: thread.archived ? "Unarchive" : "Archive",
      icon: thread.archived ? "archive-restore" : "archive",
      run: async () => {
        await call("archive_thread", { thread: thread.id, archived: !thread.archived });
        await moveOn(thread.archived || state.archived ? [] : [thread.id]);
      },
    },
    {
      local: true, key: "delete", label: "Delete conversation", icon: "trash", danger: true,
      disabled: held || thread.terminal,
      hint: held ? "stop it first" : thread.terminal ? "open in a terminal" : null,
      run: async () => {
        const sure = await ask({
          title: t("Delete this conversation?"),
          body: t("Everything said in it is deleted for good, with its sandbox and a worktree no other conversation works in. What Orochi recorded of its runs goes too."),
          verb: t("Delete"),
        });
        if (!sure) return;
        if (!(await did("delete_thread", { thread: thread.id }))) return;
        forget([thread.id]);
        await moveOn([thread.id]);
      },
    },
  ];
}

/// One checkout's card. A worktree of Orochi's own lasts as long as the conversations in it, so
/// removing it is deleting them, and the question says what goes and what is kept.
function placeMenu(project, { cwd, threads, branch }, { primary, folded, toggle }) {
  const own = threads.length > 0 && threads.every((th) => th.worktree);
  const held = threads.some((th) =>
    ["working", "needs_you", "queued", "background", "held"].includes(th.status) || th.terminal,
  );
  return [
    ...(primary
      ? [
          { local: true, key: "open", label: "Open", icon: "folder-open", run: () => openWorkspace(project) },
          { key: "new", label: "New thread", icon: "plus", run: () => startIn(project.root, false, true) },
        ]
      : []),
    ...(threads.length
      ? [{
          key: "fold", label: folded ? "Show conversations" : "Hide conversations",
          icon: folded ? "chevron-down" : "chevron-right", run: toggle,
        }]
      : []),
    "sep",
    { local: true, key: "reveal", label: "Reveal in Finder", icon: "folder-open", run: () => call("open_folder", { root: cwd }) },
    { key: "copy", label: "Copy path", icon: "copy", run: () => copyText(cwd) },
    ...(branch ? [{ key: "copy-branch", label: "Copy branch name", icon: "git-branch", run: () => copyText(branch) }] : []),
    ...(own
      ? [
          "sep",
          {
            local: true, key: "delete", label: "Delete worktree", icon: "trash", danger: true,
            disabled: held,
            hint: held ? "stop it first" : null,
            run: async () => {
              const sure = await ask({
                title: t("Delete this worktree?"),
                body: `${branch || cwd} — ${t("Every conversation in it, archived ones included, is deleted for good, and the worktree goes with them. Uncommitted changes are kept as a ref and a branch with commits stays, both until conversations that old would be gone.")}`,
                verb: t("Delete"),
              });
              if (!sure) return;
              // The window lists some of them; the store knows them all.
              const deleted = await call("delete_worktree", { cwd });
              if (!Array.isArray(deleted)) return;
              forget(deleted, { cwd });
              await moveOn(deleted);
            },
          },
        ]
      : []),
  ];
}

/// The list itself, where no row is: what is added to it and what it shows.
function sidebarMenu() {
  return [
    { local: true, key: "add", label: "Add a project", icon: "plus", run: () => addProject() },
    { key: "new", label: "New thread", icon: "pencil", run: () => el("new-thread").click?.() },
    "sep",
    {
      key: "archived", label: "Show archived conversations", icon: "archive", on: state.archived,
      run: async () => {
        state.archived = !state.archived;
        remember("archived", state.archived);
        await refresh(false);
      },
    },
  ];
}

/// Something said in a conversation: its text as it was written, Markdown and all.
function messageMenu(voice) {
  return [
    { key: "copy", label: "Copy message", icon: "copy", run: () => copyText(voice.text) },
    ...(voice.root ? [{ key: "reply", label: "Reply in thread", icon: "message", run: () => showMessage(voice) }] : []),
    ...(voice.mine
      ? [{
          key: "again", label: "Put in the message box", icon: "pencil",
          run: () => {
            const box = el("message");
            box.value = voice.text;
            box.focus?.();
          },
        }]
      : []),
  ];
}

/// A link in a message: a file of the conversation's folder, or an address.
function linkMenu(target, file, thread) {
  if (file && thread) {
    return fileMenu(thread, file.path, {
      open: () => state.thread === thread && showFiles(file.path, file.line),
    });
  }
  return [
    ...(/^https?:\/\//i.test(target) && tabs.thread
      ? [{ key: "browse", label: PEER ? "Open in the browser" : "Open in a browser tab", icon: "globe", run: () => openWebLink(target) }]
      : []),
    { key: "copy-link", label: "Copy link", icon: "link", run: () => copyText(target) },
  ];
}

// What a message names that can be opened — a file, a folder, an address — is clicked to choose
// how: the click never opens anything by itself, and the right-click keeps its own menu.

/// Makes `node` say it can be pressed (the pointer, the hover, the focus ring) and be pressed,
/// by the mouse or the keyboard. Words being selected across it are not a click.
function pressable(node, choose) {
  node.classList.add("can-open");
  node.setAttribute("title", t("Click to choose how to open it"));
  node.setAttribute("aria-haspopup", "menu");
  if (!["BUTTON", "A"].includes(node.tagName)) {
    node.setAttribute("role", "button");
    node.setAttribute("tabindex", "0");
    node.addEventListener("keydown", (event) => {
      if (event.key !== "Enter" && event.key !== " ") return;
      event.preventDefault?.();
      press(event);
    });
  }
  const press = (event) => {
    event.preventDefault?.();
    event.stopPropagation?.();
    if (selecting()) return;
    // Under the words, which stay to be read; the keyboard has no pointer to open it at.
    const box = node.getBoundingClientRect?.();
    choose({ clientX: event.clientX || box?.left, clientY: box ? box.bottom + 4 : event.clientY });
  };
  node.addEventListener("click", press);
  return node;
}

/// An address: in this window beside the conversation, or in the person's own browser.
function chooseAddress(at, url) {
  if (/^mailto:/i.test(url)) {
    const address = url.slice(7).split("?")[0];
    return openMenu(at, [
      { head: address },
      { key: "mail", label: "Write an email", icon: "message", run: () => call("open_web", { url }) },
      { key: "copy", label: "Copy address", icon: "copy", run: () => copyText(address) },
    ]);
  }
  openMenu(at, [
    { head: url },
    ...(tabs.thread && !PEER ? [{ key: "browse", label: "Open in a browser tab", icon: "globe", run: () => openWebLink(url) }] : []),
    { key: "external", label: "Open in your browser", icon: "external-link", run: () => (PEER ? openWebLink(url) : call("open_web", { url })) },
    "sep",
    { key: "copy-link", label: "Copy link", icon: "link", run: () => copyText(url) },
  ]);
}

/// A file or a folder. One outside the conversation's folder is only shown in its own, and one
/// that would run is never offered to be opened.
function choosePlace(at, thread, found, line = null) {
  const { path } = found;
  const here = path !== null && tabs.thread === thread;
  openMenu(at, [
    { head: found.full },
    ...(here && !found.dir ? [{ key: "tab", label: "Open in a tab", icon: "columns", run: () => openFileTab(path, { line }) }] : []),
    ...(here && !found.dir && /\.html?$/i.test(path)
      ? [{ key: "preview", local: true, label: "Open in a browser tab", icon: "globe", run: () => openBrowserTab("", path) }]
      : []),
    ...(path !== null && !found.dir && !found.runs
      ? [{ key: "app", local: true, label: "Open in its app", icon: "external-link", run: () => call("open_path", { thread, path, reveal: false }) }]
      : []),
    ...(here && found.dir ? [{ key: "files", label: "Show in Files", icon: "folder", run: () => showFolder(path) }] : []),
    { key: "reveal", local: true, label: "Reveal in Finder", icon: "folder-open", run: () => call("reveal_path", { path: found.full }) },
    "sep",
    { key: "copy", label: "Copy path", icon: "copy", run: () => copyText(found.full) },
  ]);
}

/// What the paths being drawn name, asked for all at once: `found` for one that is there, null
/// for one that is not, which is looked for again a little later.
const located = new Map();
let locating = null;
function locate(thread, path, near = []) {
  const key = JSON.stringify([thread, path, near]);
  const known = located.get(key);
  if (known && Date.now() < known.until) return known.found;
  if (located.size > 1000) located.clear();
  if (!locating || locating.thread !== thread) {
    const batch = { thread, paths: [] };
    locating = batch;
    batch.reply = Promise.resolve().then(() => {
      if (locating === batch) locating = null;
      return quietly("locate_paths", { thread, paths: batch.paths });
    });
  }
  const { reply, paths } = locating;
  const index = paths.push({ path, near }) - 1;
  const entry = { until: Infinity };
  entry.found = reply.then((all) => {
    const found = all?.[index] ?? null;
    entry.until = Date.now() + (found ? 60000 : 5000);
    return found;
  });
  located.set(key, entry);
  return entry.found;
}

const LINE = /:(\d+)(?::\d+)?$/;
const EXTENSION = /\.[A-Za-z][A-Za-z0-9]{0,9}$/;

/// The folders written out in the message being drawn: where a bare file name in it may be.
let nearby = [];
const WRITTEN = /(?<![\w/:.~@#%=-])(?:(?:~|\.\.?)?\/(?!\/)|[\w.@+-]+\/)[\w.@+/-]*\w(?::\d+)?/g;
function foldersIn(source) {
  const spans = [...source.matchAll(/`([^`\n]+)`/g)].map((m) => m[1].trim()).filter((s) => !/^[a-z]+:\/\//i.test(s));
  const all = [...spans, ...[...source.matchAll(WRITTEN)].map((m) => m[0])];
  return [...new Set(all.filter((p) => p.includes("/")).map((p) => p.slice(0, p.lastIndexOf("/")) || "/"))].slice(0, 8);
}

/// `node` holds what may be a path: once it is known to be there, it can be pressed.
function offerPath(node, value) {
  const thread = state.thread;
  if (!thread || value.length > 400 || /[\n\0]/.test(value)) return;
  const line = Number(value.match(LINE)?.[1]) || null;
  const path = value.replace(LINE, "");
  const rooted = /^(?:~|\.\.?)?\/(?!\/)./.test(path);
  if (!rooted && ((/\s/.test(path) && !EXTENSION.test(path)) || !(EXTENSION.test(path) || path.includes("/")) || /^[a-z]+:/i.test(path))) return;
  const strip = previews;
  locate(thread, path, path.includes("/") ? [] : nearby).then((found) => {
    if (found) strip?.show(thread, found);
    if (found) pressable(node, (at) => choosePlace(at, thread, found, line));
  });
}

/// Where the message being drawn shows what it names: a picture or a recording written as a path
/// is seen under the words, without being pressed. Null outside a message.
let previews = null;
const PREVIEWS = 4;
const previewTiles = new Map();

/// `shown` is what the turn has in the conversation already (`share_file`, a screenshot).
function previewsUnder(body, voice) {
  const shown = new Set(voice.shown || []);
  let row = null;
  const strip = {
    seen: new Set(),
    show(thread, found) {
      const { path } = found;
      const kind = path && !found.dir ? mediaKind(path) : null;
      if (!kind || strip.seen.has(path) || shown.has(path.split("/").pop()) || strip.seen.size >= PREVIEWS) return;
      strip.seen.add(path);
      // The same tile across redraws, so a picture does not blink while the reply is written.
      const key = `${thread}\n${voice.at}\n${path}\n${found.modified_at}`;
      let tile = previewTiles.get(key);
      if (!tile) {
        tile = text("figure", "media-card");
        const media = treeMedia(thread, path, kind, found.modified_at);
        if (kind === "image") media.addEventListener("click", () => enlargeImage(media.getAttribute("src"), path, media));
        media.addEventListener("error", () => tile.remove());
        tile.append(media, text("figcaption", null, path.split("/").pop()));
        if (previewTiles.size > 60) previewTiles.delete(previewTiles.keys().next().value);
        previewTiles.set(key, tile);
      }
      if (!row) body.append(row = text("div", "sent-files"));
      row.append(tile);
    },
  };
  return strip;
}

/// A picture or a recording of the conversation's folder, streamed from the disk as it is
/// looked at. `stamp` is when it was written: one written over has another address.
function treeMedia(thread, path, kind, stamp) {
  const node = document.createElement(kind === "image" ? "img" : kind);
  if (kind === "image") {
    node.setAttribute("loading", "lazy");
    node.setAttribute("alt", path);
  } else {
    node.setAttribute("controls", "");
    node.setAttribute("preload", "metadata");
  }
  node.className = `media-${kind}`;
  node.setAttribute("src", `${MEDIA_BASE}/${PEER ? `peer/${PEER.key}/` : ""}tree/${encodeURIComponent(thread)}/${encodeURIComponent(path)}?at=${stamp || 0}`);
  return node;
}

/// Text as it is, with the paths written in it made to be pressed.
function words(host, value) {
  let at = 0;
  for (const match of value.matchAll(WRITTEN)) {
    const path = match[0].replace(LINE, "");
    if (!EXTENSION.test(path) && !/^~?\/[^/]+\//.test(path)) continue;
    if (match.index > at) host.append(document.createTextNode(value.slice(at, match.index)));
    const node = text("span", null, match[0]);
    offerPath(node, match[0]);
    host.append(node);
    at = match.index + match[0].length;
  }
  if (at < value.length) host.append(document.createTextNode(value.slice(at)));
}

/// The Files pane with a folder of the tree open in it.
async function showFolder(path) {
  showPane("files", { draw: false });
  const { tree } = state;
  await drawFiles(!tree.dirs.has(""));
  const parts = path.split("/").filter(Boolean);
  for (let i = 1; i <= parts.length && state.tree === tree; i += 1) {
    const dir = parts.slice(0, i).join("/");
    if (tree.dirs.has(dir) || (await loadDir(dir))) tree.open.add(dir);
  }
  if (state.tree !== tree) return;
  if (tree.file) closeFile();
  tree.cursor = path;
  remember(`tree:${tree.thread}`, [...tree.open]);
  drawTreeRows();
}

/// A web link opened from a conversation: a browser tab of its own, on the side the
/// person is not reading, so the message stays in view.
function openWebLink(url) {
  if (PEER) {
    // A server the agents started answers on that computer, not on this one.
    if (/^https?:\/\/(localhost|127\.|0\.0\.0\.0|\[::1?\])/i.test(url)) return report(t("That address is on the other computer. It can only be opened there."));
    return void call("open_web", { url });
  }
  if (!tabs.thread) {
    report(t("Open a conversation to browse"));
    return;
  }
  const mine = tabs.order.filter((id) => tabs.tabs[id]?.kind === "browser" && !tabs.tabs[id]?.watch).length;
  if (mine >= BROWSERS_PER_THREAD) {
    report(`${t("Only this many browser tabs per conversation")} (${BROWSERS_PER_THREAD})`);
    return;
  }
  addTabQuietly("b", { kind: "browser", title: readableUrl(url) || t("Browser"), url, preview: null });
}

/// A file or a folder of the conversation's tree, wherever it is named: the Files pane, the
/// Changes list, a link in a message, a tab.
function fileMenu(thread, path, { dir = false, missing = false, open = null, tree = false } = {}) {
  const there = Boolean(thread) && !missing;
  const parent = dir ? path : path.includes("/") ? path.slice(0, path.lastIndexOf("/")) : "";
  return [
    ...(tree && there
      ? [
          { local: true, key: "new-file", label: "New file…", icon: "file", run: () => makeEntry(thread, parent, false) },
          { local: true, key: "new-folder", label: "New folder…", icon: "folder-open", run: () => makeEntry(thread, parent, true) },
          { local: true, key: "rename", label: "Rename…", icon: "pencil", run: () => renameEntry(thread, path) },
          "sep",
        ]
      : []),
    ...(open ? [{ key: "open", label: dir ? "Open folder" : "Open", icon: dir ? "folder-open" : "file", run: open }] : []),
    ...(!dir && there && tabs.thread === thread
      ? [{ key: "tab", label: "Open in a tab", icon: "columns", run: () => openFileTab(path) }]
      : []),
    ...(!dir && there
      ? [{ local: true, key: "editor", label: "Open in editor", icon: "pencil", run: () => call("open_path", { thread, path, reveal: false }) }]
      : []),
    ...(there
      ? [{ local: true, key: "reveal", label: "Reveal in Finder", icon: "folder-open", run: () => call("open_path", { thread, path, reveal: true }) }]
      : []),
    "sep",
    { key: "mention", label: "Mention in the message", icon: "message", run: () => mention(path) },
    { key: "copy", label: "Copy path", icon: "copy", run: () => copyText(path) },
  ];
}

/// A tab of the conversation: what it shows decides what else can be done with it.
function tabMenu(id, g) {
  const tab = tabs.tabs[id];
  const group = tabs.groups[g];
  const others = (group?.ids || []).filter((other) => other !== id && other !== "chat");
  const split = tabs.groups.length === 2;
  const movable = !(tabs.groups.length === 1 && (group?.ids.length || 0) < 2);
  return [
    ...(id !== "chat" ? [{ key: "close", label: "Close tab", icon: "x", run: () => closeTabAsking(id) }] : []),
    {
      key: "close-others", label: "Close other tabs", icon: "x", disabled: !others.length,
      run: () => {
        for (const other of others) closeTab(other);
        showTab(id);
      },
    },
    "sep",
    ...(tab?.preview
      ? [{
          key: "keep", label: "Keep open", icon: "pin",
          run: () => {
            tab.preview = false;
            persistTabs();
            drawTabs();
          },
        }]
      : []),
    ...(movable
      ? [{ key: "move", label: "Move to the other side", icon: "columns", run: () => moveTab(id, g === 0 ? 1 : 0) }]
      : []),
    ...(split ? [{ key: "join", label: "Join the two sides", icon: "columns", run: () => toggleSplit() }] : []),
    ...(tab?.kind === "file" && tab.path
      ? [
          "sep",
          { local: true, key: "editor", label: "Open in editor", icon: "pencil", run: () => call("open_path", { thread: tabs.thread, path: tab.path, reveal: false }) },
          { local: true, key: "reveal", label: "Reveal in Finder", icon: "folder-open", run: () => call("open_path", { thread: tabs.thread, path: tab.path, reveal: true }) },
          { key: "copy", label: "Copy path", icon: "copy", run: () => copyText(tab.path) },
        ]
      : []),
    ...(tab?.kind === "browser" && tab.url
      ? ["sep", { key: "copy-link", label: "Copy link", icon: "link", run: () => copyText(tab.url) }]
      : []),
  ];
}

function projectMenu(project) {
  const inside = project.threads.map((th) => th.id);
  const held = project.threads.some((th) =>
    ["working", "needs_you", "background", "held"].includes(th.status) || th.terminal,
  );
  return [
    { key: "new", label: "New thread", icon: "plus", run: () => startIn(project.root, false, true) },
    { key: "new-worktree", label: "New thread in a worktree", icon: "git-branch", run: () => startIn(project.root, true, true) },
    ...(project.github && !project.missing
      ? [{ local: true, key: "issues", label: "Issues", icon: "circle-dot", run: () => openIssues(project) }]
      : []),
    {
      local: true, key: "rename", label: "Rename", icon: "pencil",
      run: () => {
        state.renaming = { kind: "project", id: project.id };
        drawSidebar();
      },
    },
    {
      local: true, key: "pin", label: project.pinned ? "Unpin" : "Pin", icon: project.pinned ? "pin-off" : "pin",
      run: async () => {
        await call("pin_project", { project: project.id, pinned: !project.pinned });
        await refresh(false);
      },
    },
    "sep",
    { local: true, key: "place", label: "Where it runs…", icon: "box", run: () => openPanel("sandboxes") },
    { local: true, key: "reveal", label: "Reveal in Finder", icon: "folder-open", run: () => call("open_folder", { root: project.root }) },
    { key: "copy", label: "Copy path", icon: "copy", run: () => copyText(project.root) },
    "sep",
    {
      key: "archived", label: "Show archived conversations", icon: "archive", on: state.archived,
      run: async () => {
        state.archived = !state.archived;
        remember("archived", state.archived);
        await refresh(false);
      },
    },
    {
      local: true, key: "hide", label: "Hide project", icon: "eye-off",
      run: async () => {
        await call("hide_project", { project: project.id, hidden: true });
        await moveOn(inside);
      },
    },
    {
      local: true, key: "delete", label: "Delete project", icon: "trash", danger: true,
      disabled: held,
      hint: held ? "stop it first" : null,
      run: async () => {
        const n = project.threads.length;
        const sure = await ask({
          title: t("Delete this project?"),
          body: `${project.name} — ${
            n === 0
              ? t("Nothing is in it yet. The folder is kept; its sandbox, worktrees and what Orochi remembered and recorded of it go.")
              : n === 1
                ? t("Its one conversation is deleted for good. The folder is kept; its sandbox, worktrees and what Orochi remembered and recorded of it go.")
                : t("{n} conversations are deleted for good. The folder is kept; its sandbox, worktrees and what Orochi remembered and recorded of it go.").replace("{n}", n)
          }`,
          verb: t("Delete"),
        });
        if (!sure) return;
        if (!(await did("delete_project", { project: project.id }))) return;
        forget(inside, { project });
        await moveOn(inside);
      },
    },
  ];
}

// On a Mac a Control-click is the secondary click, and WebKit may follow its `contextmenu` with
// a `click`: that click must neither close the menu it has just opened nor press what is under it.
const MAC = /Mac/i.test((typeof window !== "undefined" && window.navigator?.platform) || "");
document.addEventListener("click", (event) => {
  if (MAC && event.ctrlKey && !event.metaKey) {
    event.preventDefault?.();
    event.stopPropagation?.();
  }
}, true);
document.addEventListener("click", (event) => {
  if (MAC && event.ctrlKey && !event.metaKey) return;
  if (!el("context-menu").contains?.(event.target)) closeMenu();
});
document.addEventListener("contextmenu", (event) => {
  closeMenu();
  if (!systemMenu(event.target)) event.preventDefault?.();
});
menuOn(el("projects"), sidebarMenu);
menuOn(el("projects-head"), sidebarMenu);
// A right-click on the menu itself is not a request for the browser's own menu.
el("context-menu").addEventListener("contextmenu", (event) => {
  event.preventDefault();
  event.stopPropagation?.();
});
document.addEventListener("keydown", (event) => {
  const menu = el("context-menu");
  if (menu.hidden) return;
  if (event.key === "Escape") {
    event.preventDefault?.();
    closeMenu();
  } else if (event.key === "ArrowDown" || event.key === "ArrowUp") {
    event.preventDefault?.();
    const rows = [...menu.querySelectorAll("button")].filter((b) => !b.disabled);
    const at = rows.indexOf(event.target);
    const step = event.key === "ArrowDown" ? 1 : -1;
    rows[(at + step + rows.length) % rows.length]?.focus?.();
  }
});
el("projects").addEventListener("scroll", closeMenu);

// Thread --------------------------------------------------------------------
function chip(item) {
  const d = item.data || {};
  const parts = [d.agent, d.model, d.reasoning].filter(Boolean).join(" · ");
  const node = text("div", "route");
  const chipped = text("span", "chip");
  chipped.append(drawn("git-branch"));
  chipped.append(text("span", null, parts));
  node.append(chipped);
  if (d.resumed) node.append(document.createTextNode("  continues the recorded session"));
  return node;
}

function checks(item) {
  const d = item.data || {};
  const node = text("div", "checks");
  // Only what was established is said: "verified" where real checks passed, "failed" and
  // "stopped" where it did not finish. A turn that ended with nothing checked says nothing — that
  // is the common case, and a word for it on every turn read as a fault. The checks that did run
  // are listed below, and the store keeps the outcome (`partial_success`, and `owed`) for
  // learning and for `orochi runs`.
  const verdict = { success: "verified", failure: "failed", cancelled: "stopped" }[d.outcome];
  if (verdict) node.append(text("div", d.outcome === "success" ? "pass" : "fail", t(verdict)));
  for (const check of d.checks || []) {
    // One that could not be started found nothing wrong: it is said, and is not a failure.
    const row = text("div", check.passed ? "pass" : check.unavailable ? "unstarted" : "fail");
    row.append(drawn(check.passed ? "check" : check.unavailable ? "minus" : "x"));
    row.append(text("span", null, check.unavailable ? `${check.name} · ${t("could not be started")}` : check.name));
    node.append(row);
    // The one place check output is kept: the last lines of one that failed. Folded, under the
    // line that says what failed: a hundred lines of a test run hid that the work went on.
    if (check.tail) {
      const lines = check.tail.trim().split("\n");
      const fold = text("details", "check-output");
      fold.append(text("summary", null, lines.findLast((line) => /FAILED|failed|error|panicked/i.test(line))?.trim().slice(0, 200) || t("Output")), text("pre", null, check.tail));
      node.append(fold);
    }
  }
  return node;
}

function work(items, slot) {
  const tools = items.filter((i) => i.kind === "tool_call");
  const thoughts = items.filter((i) => i.kind === "thought");
  const summary = [];
  if (thoughts.length) summary.push("Thought");
  if (tools.length) summary.push(`${tools.length} tool call${tools.length > 1 ? "s" : ""}`);
  const node = folded(slot, "work", summary.join(", "));
  // What an agent ran inside a Task is listed under the Task, as its own work is.
  const inside = new Map();
  for (const { data } of items) if (data?.parent) inside.set(data.parent, (inside.get(data.parent) || 0) + 1);
  // Made only while the section is open: a long conversation has thousands of calls, each with
  // its output, and a page that held them all took 1.5 GB (2026-12-25).
  const box = node.node;
  const shared = basis;
  const steps = () => {
    const kept = box.steps || new Map();
    box.steps = new Map();
    return items.flatMap((item) => {
      const children = item.kind === "tool_call" && item.key ? inside.get(item.key) || 0 : 0;
      const sign = `${shared}\n${JSON.stringify([item, children])}`;
      const had = kept.get(item.seq);
      const made = had?.sign === sign ? had : { sign, rows: step(item, children) };
      box.steps.set(item.seq, made);
      return made.rows;
    });
  };
  box.fill = () => { if (box.children.length === 1) box.append(...steps()); };
  if (box.open) node.append(...steps());
  else box.steps = null;
  return node;
}

/// As many characters of a call's title or detail as `conversation.rs` sends.
const LABEL_CHARS = 400;
function step(item, children) {
  const d = item.data || {};
  const calls = children ? ` · ${children} ${t(children === 1 ? "call inside" : "calls inside")}` : "";
  const named = ({ title, detail }) => item.kind === "thought" ? "thinking" : `${title || "tool"} ${detail || ""}`.trim();
  const label = text("span", null, `${named(d)}${item.clipped && [d.title, d.detail].some((words) => words?.length >= LABEL_CHARS) ? "…" : ""}${calls}`);
  const row = text("div", d.parent ? "inside" : null);
  row.append(label);
  // A file the call was about opens in Files, where it can be read as it is now.
  const where = Array.isArray(d.locations) ? d.locations[0] : null;
  const path = inTree(where?.path ?? d.raw_input?.file_path ?? d.raw_input?.path);
  if (item.kind === "tool_call" && path) {
    const open = action("", () => showFiles(path, where?.line ?? null), "open-file");
    open.append(drawn("file"));
    open.append(text("span", null, path));
    row.append(open);
  }
  if (!item.clipped) return item.text ? [row, output(item.text)] : [row];
  // Only the beginning of a long one is held here; the rest is read when it is asked for.
  const thread = state.thread;
  return [row, output(item.text, item.clipped, async () => {
    const whole = await call("item", { thread, seq: item.seq });
    if (whole) label.textContent = `${named(whole)}${calls}`;
    return whole?.text;
  })];
}

// A tool's result is the tool's to size: Codex's Computer Use answers a failure with the error
// and then its whole manual, 300 lines. The first lines are shown and the rest is one press away.
const OUTPUT_LINES = 12;
function output(said, total = 0, rest = null) {
  const lines = said.split("\n");
  if (!rest && lines.length <= OUTPUT_LINES + 2) return text("pre", null, said);
  const node = document.createElement("pre");
  const shown = text("span", null, lines.slice(0, OUTPUT_LINES).join("\n"));
  const hidden = Math.max(total, lines.length) - OUTPUT_LINES;
  const more = action(hidden > 0 ? `… +${hidden} ${t("lines")}` : `… ${t("Show all")}`, async () => {
    const whole = rest ? await rest() : said;
    // It could not be read, which has been said; it can be asked for again.
    if (whole === undefined) return;
    shown.textContent = whole;
    more.remove();
  }, "output-more");
  node.append(shown, more);
  return node;
}

/// A turn that failed before anything could answer, in its own words.
function trouble(item) {
  const node = text("div", "trouble", `✗ ${item.text}`);
  node.setAttribute("role", "alert");
  return node;
}

/// What the person has entered into the surfaces an agent drew, and which tab or dialog of one
/// is open, by surface: the timeline is redrawn whenever anything changes, and what was typed
/// must not go with it.
const surfaceEntries = new Map();
const surfaceOpen = new Map();
let surfaceFocus = null;

/// A2UI's icon names as this window's own drawings.
const SURFACE_ICONS = {
  accountCircle: "user", add: "plus", arrowBack: "arrowBack", arrowForward: "arrowForward", attachFile: "paperclip",
  calendarToday: "calendar", call: "phone", camera: "camera", check: "check", close: "x", delete: "trash",
  download: "download", edit: "pencil", event: "calendar", error: "alert", fastForward: "fastForward",
  favorite: "heart", favoriteOff: "heartOff", folder: "folder", help: "help", home: "home", info: "info",
  locationOn: "mapPin", lock: "lock", lockOpen: "lockOpen", mail: "mail", menu: "menu", moreVert: "moreVert",
  moreHoriz: "ellipsis", notificationsOff: "bellOff", notifications: "bell", pause: "pause", payment: "card",
  person: "user", phone: "phone", photo: "image", play: "play", print: "print", refresh: "refresh",
  rewind: "rewind", search: "search", send: "send", settings: "settings", share: "share", shoppingCart: "cart",
  skipNext: "skipNext", skipPrevious: "skipPrevious", star: "star", starHalf: "star", starOff: "starOff",
  stop: "stop", upload: "upload", visibility: "eye", visibilityOff: "eyeOff", volumeDown: "volumeDown",
  volumeMute: "volumeMute", volumeOff: "volumeOff", volumeUp: "volumeUp", warning: "alert",
};

/// A surface an agent composed in A2UI v1.0 (`surface.rs` checked it; `a2ui.js` reads it, as
/// it does on the phone), drawn with this window's own components. `live` is whether the
/// person may still answer through it: once they have said something after it, its inputs and
/// its event buttons are a record of what was offered, and only its ways to another screen
/// still work.
function surface(item, live, localButton = null) {
  const shown = item.data;
  const key = `${item.thread_id || state.thread}:${shown.surfaceId}`;
  const source = JSON.stringify(shown.dataModel || {});
  // A model the agent sent anew replaces what was entered into the one before it.
  if (!localButton && surfaceEntries.get(key)?.source !== source) {
    surfaceEntries.set(key, { source, data: structuredClone(shown.dataModel || {}) });
    capped(surfaceEntries, 200);
  }
  const entry = localButton ? { data: {} } : surfaceEntries.get(key);
  const options = { locale: document.documentElement?.lang || undefined, t };
  const host = text("section", "surface");
  host.dataset.live = String(live);
  host.dataset.surface = shown.surfaceId;
  let tree = null;
  const paint = () => {
    tree = A2UI.view(shown, entry.data, options);
    const drawn = tree && draw(tree);
    host.replaceChildren(...(drawn ? [drawn] : []));
  };
  const write = (node, value, redraw = true) => {
    entry.data = A2UI.set(entry.data, node.path, value);
    if (redraw) paint();
  };
  const press = async (node) => {
    // Only the window can supply this closure. Neither an event name nor a
    // surfaceId in agent output grants access to a native action.
    if (localButton) {
      if (live && host.isConnected !== false && state.thread === item.thread_id) await localButton();
      return;
    }
    const pressed = A2UI.press(shown, entry.data, node, options);
    if (pressed.open !== undefined) {
      const place = A2UI.place(pressed.open);
      if (place) goTo(place);
      return;
    }
    if (!pressed.event || !live || !state.thread || host.dataset.live !== "true") return;
    const words = A2UI.compose(pressed.words, A2UI.answers(tree, options), pressed.event, pressed.metadata);
    host.dataset.live = "false";
    // Drawn again whatever comes of it: one that could not be sent can be answered again.
    spent.add(host);
    for (const tag of ["button", "input", "textarea", "select"]) {
      host.querySelectorAll(tag).forEach((control) => { control.disabled = control.dataset.goes !== "true"; });
    }
    state.since = null;
    state.sent = true;
    await call("send", { thread: state.thread, text: words });
    await call("ensure_host", { thread: state.thread });
    await refresh(true);
  };
  const field = (node, control) => {
    const id = `${key}:${node.key}`;
    control.dataset.surfaceField = id;
    control.disabled = !live;
    if (node.accessibilityLabel) control.setAttribute("aria-label", node.accessibilityLabel);
    if (node.errors?.length) control.setAttribute("aria-invalid", "true");
    control.addEventListener("focus", () => { surfaceFocus = id; });
    control.addEventListener("blur", () => { if (surfaceFocus === id) surfaceFocus = null; });
    if (surfaceFocus === id) {
      queueMicrotask(() => {
        control.focus?.();
        if (typeof control.value === "string") control.setSelectionRange?.(control.value.length, control.value.length);
      });
    }
    return control;
  };
  const wrong = (node, made) => {
    if (live) for (const error of node.errors || []) made.append(text("div", "sf-error", error));
    return made;
  };
  const labelled = (node, className, tag = "label") => {
    const made = text(tag, `sf-${className}`);
    if (node.label) made.append(text("span", "sf-label", node.label));
    return made;
  };
  const flex = (node, made) => {
    if (typeof node.weight === "number") made.style.flex = `${node.weight} 1 0`;
    return made;
  };
  function draw(node) {
    const made = flex(node, component(node));
    if (node.accessibilityLabel && !made.getAttribute("aria-label")) made.setAttribute("aria-label", node.accessibilityLabel);
    return made;
  }
  function component(node) {
    switch (node.component) {
      case "Row": case "Column": case "List": {
        const made = text("div", `sf-${node.component.toLowerCase()}`);
        if (node.justify) made.dataset.justify = node.justify;
        made.dataset.align = node.align;
        if (node.direction) made.dataset.direction = node.direction;
        for (const child of node.children) made.append(draw(child));
        return made;
      }
      case "Card": {
        const made = text("div", "sf-card");
        for (const child of node.children) made.append(draw(child));
        return made;
      }
      case "Tabs": {
        const made = text("div", "sf-tabs");
        const id = `${key}:${node.key}`;
        const at = Math.min(surfaceOpen.get(id) || 0, Math.max(0, node.tabs.length - 1));
        const strip = text("div", "sf-tab-strip");
        strip.setAttribute("role", "tablist");
        node.tabs.forEach((tab, index) => {
          const button = text("button", "sf-tab", tab.title);
          button.type = "button";
          button.dataset.goes = "true";
          button.setAttribute("role", "tab");
          button.setAttribute("aria-selected", String(index === at));
          button.addEventListener("click", () => { surfaceOpen.set(id, index); paint(); });
          strip.append(button);
        });
        made.append(strip);
        if (node.tabs[at]) made.append(draw(node.tabs[at].child));
        return made;
      }
      case "Modal": {
        const made = text("div", "sf-modal");
        const id = `${key}:${node.key}`;
        if (node.trigger) {
          const opener = text("div", "sf-modal-trigger");
          opener.append(draw(node.trigger));
          // The trigger's own button does nothing else; pressing anywhere on it opens.
          opener.addEventListener("click", () => { surfaceOpen.set(id, 1); paint(); }, true);
          made.append(opener);
        }
        if (surfaceOpen.get(id) && node.content) {
          const sheet = text("div", "sf-modal-sheet");
          sheet.setAttribute("role", "dialog");
          const close = text("button", "sf-modal-close", "×");
          close.type = "button";
          close.dataset.goes = "true";
          close.setAttribute("aria-label", t("Close"));
          close.addEventListener("click", () => { surfaceOpen.delete(id); paint(); });
          sheet.append(close, draw(node.content));
          made.append(sheet);
        }
        return made;
      }
      case "Divider": {
        const made = document.createElement("hr");
        made.className = "sf-divider";
        made.dataset.axis = node.axis;
        return made;
      }
      case "Text": {
        const made = localButton ? text("span", null, node.text) : markdown(node.text);
        made.classList.add("sf-text");
        made.dataset.variant = node.variant;
        return made;
      }
      case "Icon": {
        if (!node.svgPath) return drawn(SURFACE_ICONS[node.name] || "circle", "sf-icon");
        const made = text("span", "sf-icon");
        const svg = svgNode("svg", { viewBox: "0 0 24 24", fill: "currentColor" });
        svg.append(svgNode("path", { d: node.svgPath }));
        made.append(svg);
        return made;
      }
      case "Image": case "Video": case "AudioPlayer": {
        const made = text("figure", `sf-media sf-${node.component.toLowerCase()}`);
        if (node.variant) made.dataset.variant = node.variant;
        if (node.fit) made.dataset.fit = node.fit;
        if (!node.media?.sha) {
          made.append(text("p", "empty", node.description || t("no longer kept")));
          return made;
        }
        const of = item.thread_id || state.thread;
        const body = carried(`surface\n${of}\n${item.data?.surfaceId}\n${node.description || ""}\n${JSON.stringify(node.media)}`,
          () => mediaElement({ ...node.media, kept: true }, of));
        if (node.description) body.setAttribute(body.tagName === "IMG" ? "alt" : "aria-label", node.description);
        made.append(body);
        return made;
      }
      case "Button": {
        const made = text("button", "sf-button");
        made.type = "button";
        made.dataset.variant = node.variant;
        for (const child of node.children) made.append(draw(child));
        // Going somewhere stays possible in a record; telling the agent does not.
        const goes = Boolean(node.action?.functionCall);
        if (goes) made.dataset.goes = "true";
        made.disabled = (!goes && !live) || node.errors.length > 0;
        if (node.errors.length) made.title = node.errors.join("\n");
        made.addEventListener("click", () => press(node));
        return made;
      }
      case "TextField": {
        const made = labelled(node, "field");
        const control = field(node, document.createElement(node.variant === "longText" ? "textarea" : "input"));
        if (node.variant === "obscured") control.type = "password";
        if (node.variant === "number") control.setAttribute("inputmode", "decimal");
        control.value = node.value;
        if (node.placeholder) control.placeholder = node.placeholder;
        // Kept as it is typed, and the surface redrawn only when the field is left: replacing
        // a field under the cursor would end an input method's composition.
        control.addEventListener("input", () => write(node, control.value, false));
        control.addEventListener("change", () => paint());
        made.append(control);
        return wrong(node, made);
      }
      case "CheckBox": {
        const made = text("label", "sf-check");
        const control = field(node, document.createElement("input"));
        control.type = "checkbox";
        control.checked = node.value;
        control.addEventListener("change", () => write(node, control.checked));
        made.append(control, text("span", null, node.label));
        return wrong(node, made);
      }
      case "ChoicePicker": {
        const made = labelled(node, "choice", "div");
        const many = node.variant === "multipleSelection";
        made.setAttribute("role", many ? "group" : "radiogroup");
        made.dataset.display = node.displayStyle;
        const options = text("div", "sf-options");
        for (const option of node.options) {
          const button = text("button", "sf-option", option.label);
          button.type = "button";
          button.dataset.value = option.value;
          button.disabled = !live;
          button.setAttribute("aria-pressed", String(node.value.includes(option.value)));
          button.addEventListener("click", () => {
            const on = node.value.includes(option.value);
            const next = many
              ? (on ? node.value.filter((one) => one !== option.value) : [...node.value, option.value])
              : [option.value];
            write(node, next);
          });
          options.append(button);
        }
        made.append(options);
        return wrong(node, made);
      }
      case "Slider": {
        const made = labelled(node, "slider");
        const control = field(node, document.createElement("input"));
        control.type = "range";
        control.min = String(node.min);
        control.max = String(node.max);
        control.step = node.steps ? String((node.max - node.min) / node.steps) : "any";
        control.value = String(node.value);
        const value = text("span", "sf-slider-value", String(node.value));
        control.addEventListener("input", () => {
          value.textContent = control.value;
          write(node, Number(control.value), false);
        });
        control.addEventListener("change", () => paint());
        made.append(control, value);
        return wrong(node, made);
      }
      case "DateTimeInput": {
        const made = labelled(node, "field");
        const control = field(node, document.createElement("input"));
        control.type = node.enableDate && node.enableTime ? "datetime-local" : node.enableTime ? "time" : "date";
        // An ISO 8601 value as this kind of field takes it: the date, the time, or both.
        const fit = (value) => control.type === "date" ? value.slice(0, 10)
          : control.type === "time" ? (value.includes("T") ? value.slice(11, 16) : value.slice(0, 5))
          : value.slice(0, 16);
        control.value = fit(node.value);
        if (node.min) control.min = fit(node.min);
        if (node.max) control.max = fit(node.max);
        control.addEventListener("change", () => write(node, control.value));
        made.append(control);
        return wrong(node, made);
      }
      case "Code": {
        const pre = text("pre", "code");
        const code = text("code", null, node.text);
        if (node.language) code.dataset.lang = node.language;
        pre.append(code);
        return codeBlock(pre, node.text, node.language);
      }
      case "Badge": {
        const made = text("span", "sf-badge", node.text);
        made.dataset.tone = node.tone;
        return made;
      }
      case "Stat": {
        const made = text("div", "sf-stat");
        made.dataset.tone = node.tone;
        made.append(text("div", "sf-stat-value", node.value), text("div", "sf-stat-label", node.label));
        return made;
      }
      case "Progress": {
        const made = text("div", "sf-progress");
        const percent = Math.round(node.value * 100);
        const bar = text("div", "sf-progress-bar");
        bar.setAttribute("role", "progressbar");
        bar.setAttribute("aria-valuenow", String(percent));
        const fill = text("div", "sf-progress-fill");
        fill.style.width = `${percent}%`;
        bar.append(fill);
        const head = text("div", "sf-progress-head");
        head.append(text("span", null, node.label || ""), text("span", "sf-progress-value", `${percent}%`));
        made.append(head, bar);
        return made;
      }
      case "Steps": {
        const made = text("ul", "sf-steps");
        for (const step of node.items) {
          const row = text("li", "sf-step");
          row.dataset.state = step.state;
          row.append(
            text("span", "sf-step-mark", { done: "✓", active: "●", failed: "✗" }[step.state] || "○"),
            text("span", "sf-step-text", step.text),
          );
          made.append(row);
        }
        return made;
      }
      case "Table": {
        const wrap = text("div", "sf-table-wrap");
        const table = document.createElement("table");
        const head = document.createElement("tr");
        for (const column of node.columns) head.append(text("th", null, column));
        table.append(head);
        for (const cells of node.rows) {
          const row = document.createElement("tr");
          for (const cell of cells) {
            const made = document.createElement("td");
            inline(cell, made);
            row.append(made);
          }
          table.append(row);
        }
        wrap.append(table);
        return wrap;
      }
      // A component a newer Orochi checked and this window does not know: its words, plainly.
      default: return text("p", "sf-text", node.text || "");
    }
  }
  paint();
  return host;
}

/// How a route was chosen — an agent that could not be reached, an account cooling down, the
/// label the classifier settled on. Worth keeping and not worth reading: four of them beside
/// one reply drowned it.
function aside(notes, slot, what) {
  const count = notes.length;
  const node = folded(slot, "aside", what || `${count} routing note${count > 1 ? "s" : ""}`);
  for (const item of notes) node.append(drawnFrom(`note\n${item.seq}`, item.text, () => text("div", null, item.text)));
  return node;
}

/// A conversation opens on its newest end: the bottom is the latest. Whoever was reading further
/// up stays there while it redraws, but one that has just been opened, or switched to, was not
/// being read at all, and the position left by the previous one means nothing.
const toBottom = (host) => {
  host.scrollTop = host.scrollHeight;
  // Fonts, markdown and folded sections settle after the first layout; scroll again once they have.
  (window.requestAnimationFrame || ((f) => setTimeout(f, 0)))(() => {
    host.scrollTop = host.scrollHeight;
  });
};

/// And it stays there, as a chat does: scrolling to the bottom once was not enough, because what
/// is drawn keeps growing after it — a bar added after the turns, a picture or a font loading, a
/// reply streaming, the pane drawn while hidden and shown later. While the reader is at the
/// bottom every change of size keeps them there; scrolling up, or opening a folded section to
/// read it, lets go, and coming back down takes hold again. Away from the bottom a button takes
/// the reader back, and says so when something new arrived meanwhile (Slack's "Jump to recent").
/// `anchor` opens a conversation at a node instead of the bottom: the first unread message.
const following = new WeakMap();
const nearBottom = (host) => host.scrollTop + host.clientHeight >= host.scrollHeight - 40;
function follow(host, stick, anchor = null, opened = true) {
  let held = following.get(host);
  if (!held) {
    held = { pinned: stick, sizes: null, height: 0, grew: false, jump: null, anchor: null, landed: null, unshown: false };
    following.set(host, held);
    const keep = () => {
      if (host.clientHeight) held.unshown = false;
      if (held.anchor && host.clientHeight) return land(host, held);
      if (held.pinned && host.clientHeight) host.scrollTop = host.scrollHeight;
      else if (host.scrollHeight > held.height + 1) held.grew = true;
      held.height = host.scrollHeight;
      showJump(host, held);
    };
    host.addEventListener("scroll", () => {
      // A hidden pane has no geometry, and what it reports then says nothing about the reader.
      if (!host.clientHeight) return;
      held.pinned = nearBottom(host);
      showJump(host, held);
    });
    host.addEventListener("click", (event) => {
      if (event.target?.closest?.("summary")) held.pinned = false;
    });
    if (typeof ResizeObserver === "function") held.sizes = new ResizeObserver(keep);
    if (typeof MutationObserver === "function") {
      new MutationObserver(() => {
        watchSizes(host, held);
        keep();
      }).observe(host, { childList: true });
    }
    // A dock of no height between the list and what is under it, so the button floats just
    // above the composer whatever its height.
    const dock = text("div", "to-latest-dock");
    held.jump = text("button", "to-latest", "");
    held.jump.type = "button";
    held.jump.hidden = true;
    held.jump.addEventListener("click", () => {
      held.pinned = true;
      toBottom(host);
      showJump(host, held);
    });
    dock.append(held.jump);
    host.after?.(dock);
  }
  watchSizes(host, held);
  // A pane opened from another screen is drawn while hidden, where it cannot scroll, and drawn
  // again when shown: until it has been seen with a size it still opens where it would have.
  if (held.unshown && !opened) {
    opened = true;
    stick = true;
  }
  if (opened) held.unshown = !host.clientHeight;
  held.anchor = opened ? anchor : null;
  if (held.anchor) {
    land(host, held);
    // Fonts, markdown and folded sections settle after the first layout, as for the bottom.
    (window.requestAnimationFrame || ((f) => setTimeout(f, 0)))(() => {
      if (held.anchor === anchor || held.landed === anchor) land(host, held, anchor);
    });
    return;
  }
  held.pinned = stick;
  held.height = host.scrollHeight;
  if (stick) toBottom(host);
  showJump(host, held);
}

/// Scrolls to the opening anchor, or leaves it to `keep` while the pane has no size.
function land(host, held, anchor = held.anchor) {
  if (!host.clientHeight) return;
  held.anchor = null;
  held.landed = anchor;
  host.scrollTop = Math.max(0, (anchor.offsetTop || 0) - 24);
  held.pinned = nearBottom(host);
  held.height = host.scrollHeight;
  showJump(host, held);
}

function showJump(host, held) {
  if (held.pinned) held.grew = false;
  const away = !held.pinned && host.scrollHeight > host.clientHeight + 40;
  held.jump.hidden = !away;
  held.jump.textContent = `↓ ${t(held.grew ? "New messages" : "Jump to recent")}`;
}

function watchSizes(host, held) {
  if (!held.sizes) return;
  held.sizes.disconnect();
  held.sizes.observe(host);
  for (const child of host.children) held.sizes.observe(child);
}

function projectCheckStatus(routine) {
  if (routine.last_skipped === "unchanged") return "No project changes";
  if (routine.last_state === "held") return STATES.held;
  if (routine.last_skipped === "failed" || ["failed", "interrupted"].includes(routine.last_state)) return "Check failed";
  if (routine.last_skipped) return "Check skipped";
  if (routine.last_state === "reported") return "Report posted";
  if (routine.last_state === "quiet") return "Nothing to report";
  return routine.last_at ? "Checking" : "First check pending";
}

/// What only an assistant's conversation has: the pause switch, and what its agents proposed
/// for the person to allow. Everything else is the conversation as it is for any thread.
async function drawResident(thread) {
  const host = el("timeline");
  const id = thread.thread.id;
  const [residents, routines] = await Promise.all([call("residents", {}), call("routines", {})]);
  if (state.timelineThread !== id) return;
  const had = (name) => [...host.children].find((child) => child.classList.contains(name));
  const put = (name, node, first) => {
    const old = had(name);
    if (old && node && old.isEqualNode(node)) return;
    old?.remove();
    if (node) first ? host.prepend(node) : host.append(node);
  };
  const me = (residents || []).find((r) => r.thread_id === id);
  if (!me) {
    put("resident-bar", null);
    put("resident-proposals", null);
    return;
  }
  const api = assistantApi();
  const again = () => drawResident(state.view || thread);
  const bar = text("div", "resident-bar");
  if (!isBrain(me.name)) bar.append(text("strong", null, me.name));
  if (me.paused) bar.append(text("span", "state", t("paused")));
  const pause = text("button", "pause", t(me.paused ? "Resume" : "Pause"));
  pause.type = "button";
  pause.title = t("Stops everything it has scheduled until you resume it");
  pause.addEventListener("click", async () => {
    if ((await call("resident_action", { name: me.name, action: me.paused ? "resume" : "pause" })) === null) report(t("That did not work."));
    await again();
  });
  const check = (routines || []).find((r) => r.thread_id === id && r.id.startsWith("brain-check-"));
  if (check) {
    const at = check.last_at ? new Date(check.last_at * 1000).toLocaleString() : null;
    bar.append(
      text("strong", null, t("Project check")),
      text("span", "state", [t("Every 30 minutes"), at && `${t("Last check")} ${at}`, t(projectCheckStatus(check))].filter(Boolean).join(" · ")),
    );
    const toggle = text("button", "pause", t(check.paused ? "Resume project check" : "Pause project check"));
    toggle.type = "button";
    toggle.addEventListener("click", async () => {
      toggle.disabled = true;
      if ((await call("routine_action", { id: check.id, action: check.paused ? "resume" : "pause" })) === null) report(t("That did not work."));
      await again();
    });
    bar.append(toggle);
    pause.textContent = t(me.paused ? "Resume" : "Pause everything it has scheduled");
  }
  if (isBrain(me.name)) {
    const policy = text("button", "policy", t("Policy for all projects"));
    policy.type = "button";
    policy.title = t("What every agent in every project is told holds for all your work");
    policy.addEventListener("click", () => editPolicy(me.name));
    bar.append(policy);
  }
  // What its scheduled turns may change with nobody there. It gives rights on this computer,
  // so it is set at this computer.
  if (!PEER) {
    const reach = document.createElement("select");
    reach.className = "reach";
    reach.title = t("What its scheduled work may change while nobody is there. Anything it asks beyond this waits for you.");
    for (const [value, label] of [["default", "Scheduled work: as in Settings"], ["read", "Scheduled work: reads only"], ["home", "Scheduled work: writes its own folder"], ["full", "Scheduled work: writes anywhere"]]) {
      const option = text("option", null, t(label));
      option.value = value;
      reach.append(option);
    }
    reach.value = me.reach || "default";
    reach.addEventListener("change", async () => {
      if ((await call("set_resident_reach", { name: me.name, reach: reach.value })) === null) report(t("That did not work."));
      await again();
    });
    bar.append(reach);
  }
  bar.append(pause);
  bar.dataset.resident = me.name;
  put("resident-bar", bar, true);
  const asked = (routines || []).filter((r) => r.thread_id === id && r.proposed);
  let box = null;
  if (api?.proposalCard && asked.length) {
    box = text("div", "resident-proposals");
    box.dataset.asked = JSON.stringify(asked);
    const ctx = { ...assistantContext(), refresh: again };
    for (const routine of asked) box.append(api.proposalCard(routine, ctx));
  }
  put("resident-proposals", box);
}

/// What the person said holds for all their projects, read and written by themselves. Orochi
/// leaves out a line that sends outside, skips a check, destroys, takes more rights or reads a
/// secret, and says which.
async function editPolicy(name) {
  state.panel = "policy";
  const dialog = el("panel");
  dialog.dataset.kind = "ticket";
  el("panel-title").textContent = t("Policy for all projects");
  const host = text("div", "resident-policy");
  el("panel-body").replaceChildren(host);
  dialog.showModal();
  const kept = await call("resident_policy", {});
  if (state.panel !== "policy") return;
  const area = document.createElement("textarea");
  area.rows = 12;
  area.value = kept?.policy || "";
  const said = text("p", "empty", "");
  const save = text("button", "primary", t("Save"));
  save.type = "button";
  save.addEventListener("click", async () => {
    save.disabled = true;
    const done = await call("save_resident_policy", { name, policy: area.value });
    save.disabled = false;
    if (!done) return report(t("That did not work."));
    area.value = done.policy;
    said.textContent = done.left_out.length
      ? `${t("Saved. Left out, because it sends outside, skips a check, destroys, takes more rights or reads a secret:")} ${done.left_out.join(" / ")}`
      : t("Saved. Every new agent session in every project starts with it.");
  });
  host.append(
    text("p", "empty", t("One rule a line. Every agent in every project is shown this before its work, as yours. You can also tell Orochi Brain in words and it writes it here.")),
    area,
    said,
    save,
  );
}

const isBrain = (name) => name === "assistant" || name === "orochi-brain";
const residentLabel = (name) => isBrain(name) ? "Orochi Brain" : name;

/// A conversation is read again whole at every change, several times a minute while an agent
/// works, and only what changed in it may be drawn again: made anew, a picture is blank until it
/// has been read (WKWebView, 2026-12-24: 30 of 30, against 0 of 30 kept), a section someone
/// opened closes, and the words they had selected are let go. So each part of a drawing has a
/// place (`slot`) and what it was made from (`sign`); where both are as they were, the node on
/// the page stays, and `arrange` moves nothing that is already where it belongs. **Everything a
/// part shows or closes over is in its sign, or in the `basis` its whole drawing shares.**
const drawings = new WeakMap();
let drawing = null;
let basis = "";
/// Parts that may not be kept although nothing they were made from changed.
const spent = new WeakSet();
function redraw(host, sharedBy, draw, anew = false) {
  const outer = [drawing, basis];
  drawing = { before: (!anew && drawings.get(host)) || new Map(), now: new Map() };
  basis = sharedBy;
  try {
    return draw();
  } finally {
    drawings.set(host, drawing.now);
    [drawing, basis] = outer;
  }
}
/// The part at `slot`, made by `make` only where `sign` is not what it was. What is made inside
/// another part is that part's: made anew, it still takes over the pictures of the one before.
function part(slot, sign, make) {
  if (!drawing) return make();
  const scope = drawing;
  // The same thing twice in one place is two nodes.
  const had = scope.before.get(slot)?.shift();
  let made = had;
  if (had && had.sign === sign && !spent.has(had.node)) {
    followFiles(had);
  } else {
    drawing = { before: had?.inside || new Map(), now: new Map() };
    try {
      made = { sign, node: make(), inside: drawing.now };
    } finally {
      drawing = scope;
    }
  }
  if (!scope.now.has(slot)) scope.now.set(slot, []);
  scope.now.get(slot).push(made);
  return made.node;
}
function followFiles(made) {
  made.node.refreshMedia?.();
  for (const inside of made.inside.values()) inside.forEach(followFiles);
}
/// A part whose slot says all there is to it, whatever the drawing's basis: a picture, or a
/// frame that is filled at every drawing.
const carried = (slot, make) => part(slot, "", make);
const drawnFrom = (slot, from, make) => part(slot, `${basis}\n${JSON.stringify(from)}`, make);

/// `nodes` as the children of `host`, touching only what is not already so.
function arrange(host, nodes) {
  const wanted = new Set(nodes);
  for (const child of [...host.childNodes]) if (!wanted.has(child)) child.remove();
  nodes.forEach((node, index) => {
    if (host.childNodes[index] !== node) host.insertBefore(node, host.childNodes[index] || null);
  });
}
const setText = (node, words) => {
  if (node.textContent !== words) node.textContent = words;
};

/// A node that stays while what is in it changes: it is filled as it is drawn, and `settle`
/// puts that on the page.
class Frame {
  constructor(node, first = []) {
    this.node = node;
    this.kids = [...first];
  }
  get dataset() { return this.node.dataset; }
  append(...kids) { this.kids.push(...kids); }
  settle() {
    if (this.words !== undefined) setText(this.node.words, this.words);
    arrange(this.node, this.kids.map((kid) => (kid instanceof Frame ? kid.settle() : kid)));
    return this.node;
  }
}
const frame = (slot, className) => new Frame(carried(slot, () => text("div", className)));
/// A section that opens on a click, and stays as the person left it.
function folded(slot, className, words) {
  const node = carried(slot, () => {
    const made = document.createElement("details");
    made.className = className;
    made.head = text("summary", null);
    made.words = text("span", null, "");
    made.head.append(drawn("chevron-right"), made.words);
    made.addEventListener("toggle", () => { if (made.open) made.fill?.(); });
    return made;
  });
  const made = new Frame(node, [node.head]);
  made.words = words;
  return made;
}

/// For what is quick to make and hard to name the makings of (the list, the side panes): made
/// again, and put on the page only where it came out different. `sign` is what a part acts on
/// without showing it. One that is replaced hands its pictures on.
const signed = new WeakMap();
function settle(host, parts) {
  const had = new Map();
  for (const child of host.children) if (signed.has(child)) had.set(signed.get(child).key, child);
  arrange(host, parts.map(({ key, sign = "", node }) => {
    const old = had.get(key);
    if (old === node || (old && signed.get(old).sign === sign && old.isEqualNode(node))) return old;
    if (old) {
      const pictures = [...old.querySelectorAll("img")];
      for (const image of node.querySelectorAll("img")) {
        const at = pictures.findIndex((one) => one.isEqualNode(image));
        if (at >= 0) image.replaceWith(pictures.splice(at, 1)[0]);
      }
    }
    signed.set(node, { key, sign });
    return node;
  }));
}
/// The same for a pane that is a list of rows, by where each stands.
const settleRows = (host, made, sign = "") =>
  settle(host, [...made.children].map((node, index) => ({ key: index, sign, node })));

function brainPortrait(className, source = "orochi-brain-team.png") {
  return carried(`portrait\n${className}\n${source}`, () => makePortrait(className, source));
}
function makePortrait(className, source) {
  const portrait = text("img", className);
  portrait.src = source;
  portrait.alt = "";
  return portrait;
}

/// Where work Orochi Brain handed over stands, once its card says it was handed over.
const handedOver = { working: "Team at work", completed: "Work finished", failed: "Work ended in failure", stopped: "Work stopped", taken: "Continued by you" };
/// Where the work a hand-over waits for stands. Keep alike with the phone's `waitStates`.
const waitStates = { working: "team at work", asking: "asked a question, not answered yet", finished: "finished", failed: "ended in failure", not_started: "not started yet" };
function brainActionCard(item) {
  const { title, detail, project } = item.data;
  const thread = item.data.thread;
  const label = {
    awaiting_approval: "Waiting for approval",
    queued: "Queued",
    waiting: "Waiting for earlier work",
    running: "In progress",
    completed: "Completed",
    declined: "Declined",
    failed: "Could not complete the action",
  }[item.status];
  const stands = item.status === "completed" && handedOver[item.data.outcome];
  const card = text("div", "project-launch brain-action");
  card.append(
    text("strong", null, t(title)),
    text("div", "project-launch-status", stands ? t(stands) : label ? t(label) : ""),
    text("div", "project-launch-path", detail?.split("\n", 1)[0]),
  );
  if (item.status === "waiting") {
    for (const wait of item.data.waits || []) {
      card.append(text("div", "project-launch-path", `${t("Waits for")} ${[wait.project, wait.title].filter(Boolean).join(" · ")} — ${t(waitStates[wait.state] || "")}`));
    }
  }
  if (item.text) card.append(text("div", "project-launch-error", item.text));
  const target = project && state.navigationProjects.find((row) => row.id === project);
  if (thread || target) {
    const button = text("button", "project-launch-open", t(thread ? "Open conversation" : "Open project"));
    button.type = "button";
    button.addEventListener("click", () => thread ? select(thread) : openWorkspace(target));
    card.append(button);
  }
  return card;
}

function brainCheckReport(item) {
  const card = text("div", "post");
  card.dataset.brainVoice = "true";
  const who = text("div", "who");
  who.append(brainPortrait("brain-speaker", "orochi-brain-speaker.png"), text("span", "name", "Orochi Brain"));
  if (item.at) who.append(text("span", "at", clock(item.at)));
  card.append(who);
  const body = text("div", "body");
  for (const update of item.data.updates) {
    const entry = text("div", "brain-check-update");
    const link = text("button", "project-launch-open", [update.project, update.title].filter(Boolean).join(" · ") || t("Open conversation"));
    link.type = "button";
    link.addEventListener("click", () => select(update.thread));
    if (update.kind === "suggestion") entry.append(text("span", "chip", t("Suggestion")));
    entry.append(link, text("p", "", update.summary));
    body.append(entry);
  }
  card.append(body);
  return card;
}

function projectLaunchCard(item) {
  const { launch, root, repository, thread } = item.data;
  const status = {
    awaiting_approval: "Waiting for approval",
    queued: "Project creation queued",
    preparing: "Preparing the project",
    started: "Development session started",
    declined: "Project creation declined",
    failed: "Could not start the project",
  }[item.status];
  const stands = item.status === "started" && handedOver[item.data.outcome];
  const card = text("div", "project-launch");
  card.append(
    text("strong", null, launch.name),
    text("div", "project-launch-status", stands ? t(stands) : status ? t(status) : ""),
    text("div", "project-launch-path", root),
  );
  if (repository) card.append(text("div", "project-launch-path", repository));
  if (item.text) card.append(text("div", "project-launch-error", item.text));
  if (thread) {
    const button = text("button", "project-launch-open", t("Open development conversation"));
    button.type = "button";
    button.addEventListener("click", () => select(thread));
    card.append(button);
  }
  return card;
}

function drawTimeline(thread, said = []) {
  const host = el("timeline");
  redraw(host, conversationBasis(thread), () => drawTimelineIn(host, thread, said), state.timelineThread !== thread.thread.id);
}
/// What any part of a conversation may show besides its own rows: who everyone is called, the
/// folder paths are told from, and the icons.
function conversationBasis(thread) {
  return JSON.stringify([
    thread.thread.id, state.thread, state.cwd, state.resident?.name, state.icons, thread.thread.names,
    (state.members || []).map((m) => [m.name, m.display_name, m.org_role]),
  ]);
}
function replyCounts(thread, said) {
  const counts = new Map();
  for (const rows of [thread.items, said]) for (const row of rows) {
    if (row.reply_root && ["agent_message", "user_message", "message"].includes(row.kind)) {
      counts.set(row.reply_root, (counts.get(row.reply_root) || 0) + 1);
    }
  }
  return counts;
}
/// The turns before the ones shown, put above them with the reader left where they were.
let earlierAt = null;
const earlierWatched = new WeakSet();
async function showEarlier(id, rows = TAIL_ROWS) {
  const host = el("timeline");
  const at = { id, height: host.scrollHeight, top: host.scrollTop };
  if (!(await readEarlier(id, rows)) || state.thread !== id || state.view?.thread.id !== id) return false;
  earlierAt = at;
  state.view = heldThreads.get(id).thread;
  drawTimeline(state.view, state.said);
  return true;
}
function earlierRow(host, id) {
  if (!earlierWatched.has(host)) {
    earlierWatched.add(host);
    host.addEventListener("scroll", () => {
      if (host.clientHeight && host.scrollTop < 240 && heldThreads.get(state.thread)?.from != null) void showEarlier(state.thread);
    });
  }
  const row = text("div", "earlier");
  const button = text("button", "earlier-button", t("Show earlier messages"));
  button.type = "button";
  button.addEventListener("click", () => void showEarlier(id));
  row.append(button);
  return row;
}
function drawTimelineIn(host, thread, said) {
  // What the agents said to each other before the turns held would stand above them alone.
  if (thread.earlier) {
    const start = thread.items[0]?.at ?? 0;
    said = said.filter((row) => (row.at ?? 0) >= start);
  }
  const counts = replyCounts(thread, said);
  const target = (root) => ({ root, count: counts.get(root) || 0 });
  if (counts.size) {
    thread = { ...thread, items: thread.items.filter((row) => !row.reply_root) };
    said = said.filter((row) => !row.reply_root);
  }
  const logins = collectLogins(thread.items);
  state.conversationLogins = logins;
  const lastTurn = thread.items.at(-1)?.turn;
  if (thread.thread.status === "failed" && logins.turns.has(lastTurn)) {
    el("thread-status").textContent = t(logins.pending.has(lastTurn) ? "Needs sign-in" : "Interrupted");
  }
  const opened = state.timelineThread !== thread.thread.id;
  state.timelineThread = thread.thread.id;
  const stick = opened || state.sent || host.scrollTop + host.clientHeight >= host.scrollHeight - 40;
  state.sent = false;
  // As Slack opens a channel: at the first message that came after the person last had it open,
  // under a "New" line that stays while it is open; at the bottom when nothing came.
  if (opened) state.since = { thread: thread.thread.id, at: thread.thread.seen_at ?? null };
  const lastOpen = state.since?.thread === thread.thread.id ? state.since.at : null;
  const page = new Frame(host);
  if (thread.earlier) page.append(carried("earlier", () => earlierRow(host, thread.thread.id)));
  let turn = null;
  let pending = [];
  let notes = [];
  let newLine = null;
  const fresh = (item) => {
    if (newLine || lastOpen == null || !turn || !((item.at ?? 0) > lastOpen)) return;
    newLine = carried("new-line", () => {
      const line = text("div", "new-line");
      line.append(text("span", null, t("New")));
      return line;
    });
    // The tools and thinking folded just above a reply came with it.
    turn.kids.splice(trace && turn.kids.at(-1) === trace ? -1 : turn.kids.length, 0, newLine);
  };
  // How a reply came about — the route, how it was chosen, the tools and the thinking — is one
  // line above it, as a chat shows a message and not the machinery behind it; it opens on a click.
  let trace = null;
  // By the turn and its place in it: which row comes first among them changes as they arrive.
  const slot = (what) => {
    turn.count = (turn.count || 0) + 1;
    return `${what}\n${turn.slot}\n${turn.count}`;
  };
  const open = (id, className = "turn loose") => {
    turn = frame(id, className);
    turn.slot = id;
    page.append(turn);
    return turn;
  };
  const traced = (node, counted) => {
    if (!turn) return;
    if (!trace || trace.turn !== turn) {
      trace = folded(slot("trace"), "trace");
      trace.turn = turn;
      trace.counts = { route: null, thought: false, tools: 0, notes: 0 };
      turn.append(trace);
    }
    trace.append(node);
    const c = Object.assign(trace.counts, { ...counted, route: counted.route ?? trace.counts.route,
      thought: trace.counts.thought || Boolean(counted.thought),
      tools: trace.counts.tools + (counted.tools || 0), notes: trace.counts.notes + (counted.notes || 0) });
    trace.words = [
      c.route,
      [c.thought ? t("Thought") : null, c.tools ? `${c.tools} tool call${c.tools > 1 ? "s" : ""}` : null].filter(Boolean).join(", "),
      c.notes ? `${c.notes} routing note${c.notes > 1 ? "s" : ""}` : null,
    ].filter(Boolean).join(" · ");
  };
  const flush = () => {
    if (pending.length) {
      traced(work(pending, slot("work")), {
        tools: pending.filter((i) => i.kind === "tool_call").length,
        thought: pending.some((i) => i.kind === "thought"),
      });
    }
    pending = [];
    if (notes.length) traced(aside(notes, slot("notes")), { notes: notes.length });
    notes = [];
  };
  // What the reply is spoken by: the lead is the lead whatever phase or role it took this turn.
  const end = () => {
    trace = null;
  };
  // The channel: the person, the lead and what members posted to it. What a member and the lead
  // say about the work is a reply in that member's thread, which the side pane opens; only the
  // bar under the assignment shows it is there.
  const spoken = said
    .filter((line) => line.kind === "message")
    .map((line) => ({ ...line, kind: "said", at: line.at }));
  const handedOff = new Set(
    spoken.filter((l) => l.via === "handoff" && l.member).map((l) => lowered(l.member)),
  );
  // Who each peer is, so the one it is speaking to is named the same way it is: a member by
  // its name, Orochi as itself, and the agent leading the conversation as the lead, whatever
  // role or phase it took that turn.
  const memberNames = new Set(
    [...thread.seats.map((s) => s.member), ...said.map((l) => l.member)].filter(Boolean).map(lowered),
  );
  const roles = new Map(said.map((line) => [line.who, line.role]).filter(([, r]) => r));
  const leadRoles = new Set([
    ...thread.seats.filter((s) => s.lead).map((s) => s.role),
    ...thread.items.filter((i) => !i.member && !(i.lane > 0) && i.role).map((i) => i.role),
  ]);
  for (const s of thread.seats) if (!s.lead) leadRoles.delete(s.role);
  const speaker = (name) => {
    if (!name) return "lead";
    if (memberNames.has(lowered(name)) || name === "orochi") return name;
    const role = roles.get(name);
    return role && leadRoles.has(role) ? "lead" : role || name;
  };
  const assigned = [...new Set(said.filter((l) => l.via === "handoff" && l.member).map((l) => l.member))];
  // A delegated seat belongs to its member's thread, even when the lead has
  // moved on. Anchor the live thread under the current assignment on a rehire.
  const mine = state.live.filter((live) => live.thread_id === thread.thread.id);
  const seatsById = new Map(thread.seats.map((s) => [s.seat_id, s]));
  const working = new Map();
  for (const live of mine) {
    const seat = seatsById.get(live.seat_id);
    if (!live.background || live.lead || seat?.origin?.startsWith("user-")) continue;
    const name = seat?.member || live.role;
    working.set(lowered(name), { name, live, seat });
  }
  const latestAssignment = new Map(spoken.filter((l) => l.via === "handoff" && l.member)
    .map((l) => [lowered(l.member), l]));
  const barred = new Set();
  const bar = (name) => {
    if (barred.has(lowered(name))) return;
    barred.add(lowered(name));
    turn.append(threadBar(thread, name, said, working.get(lowered(name))));
  };
  const stream = [...thread.items, ...spoken].sort(
    (a, b) => (a.at ?? 0) - (b.at ?? 0) || (a.seq ?? 0) - (b.seq ?? 0),
  );
  // The seats that answered the person in the channel, by seat: a member continued later sits
  // under its first turn at the same ordinal, so turn and lane cannot tell its seats apart.
  const repliesInChannel = new Set(
    thread.seats.filter((s) => s.origin === "user-channel").map((s) => s.seat_id),
  );
  // What a member given a piece of the work said at its end is its report, and it is read here
  // in its own name; everything it said on the way is its thread's.
  const reports = reportsOf(thread);
  const asides = asidesOf(thread);
  const isOwn = turnsOwn(thread);
  let doing = "";
  // A post of the person's that also became a turn (it named the lead too, or the host took
  // it as a note after it was queued) is drawn once, as the turn.
  const typed = thread.items.filter((i) => i.kind === "user_message");
  const alsoTurn = (item) => item.via === "user" && !item.member &&
    typed.some((i) => i.text?.trim() === item.text?.trim() && Math.abs((i.at ?? 0) - (item.at ?? 0)) < 120000);
  let voice = null;
  const turns = new Map();
  let lastSaid = 0;
  const surfaceAt = new Map();
  const mediaByTurn = new Map();
  const workByTurn = new Map();
  const filesByTurn = new Map();
  for (const file of thread.files) filesByTurn.set(file.turn, (filesByTurn.get(file.turn) || 0) + 1);
  for (const one of thread.items) {
    if (one.kind === "user_message") lastSaid = Math.max(lastSaid, one.seq);
    if (one.kind === "media" && one.data?.name) {
      if (!mediaByTurn.has(one.turn)) mediaByTurn.set(one.turn, []);
      mediaByTurn.get(one.turn).push(one.data.name);
    }
    if (isOwn(one) && one.kind !== "stage" &&
      !(one.lane == null && (one.kind === "note" || one.kind === "unavailable"))) {
      if (!workByTurn.has(one.turn)) workByTurn.set(one.turn, []);
      workByTurn.get(one.turn).push(one);
    }
    if (one.kind === "surface" && one.data?.surfaceId) surfaceAt.set(one.data.surfaceId, one.seq);
  }
  for (const item of stream) {
    if (item.kind === "said") {
      if (alsoTurn(item)) continue;
      const key = item.member ? lowered(item.member) : null;
      // A later assignment to a member that already has its thread continues that thread.
      const assignment = key && item.via === "handoff";
      if (assignment && barred.has(key)) continue;
      // A reply in a thread is the thread's. A member that was never handed anything has no
      // parent post, so its bar stands where it first appears.
      if (key && item.via !== "handoff" && !item.broadcast) {
        if (!handedOff.has(key) && !barred.has(key)) {
          flush();
          if (!turn) open(`loose\n${item.seq}`);
          bar(item.member);
          voice = null;
        }
        continue;
      }
      flush();
      end();
      // What the person writes starts a block of its own, as a message they typed starts a
      // turn: what answers it follows it, not the end of whatever came before.
      if (!turn || item.via === "user") {
        open(`loose\n${item.seq}`);
        voice = null;
      }
      if (item.via !== "user") fresh(item);
      // The person's own post is theirs, drawn as what they typed is.
      const who = item.via === "user" ? "you" : speaker(item.who);
      // Who it was for, in words: a post to the channel that names no one is for everyone.
      // The person's post in the channel names whom it is for with its mentions.
      const to = item.via === "handoff" || (item.via === "user" && item.whom === "channel") ? null
        : !item.whom || item.whom === "all" ? t("everyone")
        : item.whom === "you" ? `to ${t("you")}`
        : item.whom === "channel" ? null : `to ${speaker(item.whom)}`;
      turn.append(
        keptPost(
          `said\n${item.seq}`,
          {
            who, to, model: item.model, at: item.at, text: item.text, mine: item.via === "user",
            agent: item.agent, provider: item.provider, mentions: item.mentions, reactions: item.reactions,
            ...target(`m:${item.seq}`), openMember: item.broadcast && !assignment && item.member,
          },
          voice === who && item.via !== "handoff",
        ),
      );
      voice = who;
      if (key && (assignment || !handedOff.has(key)) && (!working.has(key) || !handedOff.has(key) || latestAssignment.get(key) === item)) {
        bar(item.member);
        voice = null;
      }
      continue;
    }
    // A blocked member asks the person in the channel as well as its own
    // thread. Do this before filtering out the member's private work notes.
    // How long each part of the wait took; the wait itself is drawn while it lasts.
    if (item.kind === "stage") continue;
    if (loginNote(item)) {
      if (!logins.posts.has(item.seq)) continue;
      flush();
      end();
      if (!turn) open(`loose\n${item.seq}`);
      fresh(item);
      turn.append(loginPost(thread, item));
      voice = null;
      continue;
    }
    // The terminal's generic /login hint is redundant with a member's
    // action. Older hosts without a seat notice still show their hint.
    if (item.kind === "note" && item.key === "login_required" && logins.turns.has(item.turn)) continue;
    // A member's own working notes are its thread's; what it had to say reached the channel
    // as a post or stands in its thread.
    const directReply = item.kind === "agent_message" && item.member && repliesInChannel.has(item.seat_id);
    if (!directReply && !reports.has(item) && !isOwn(item)) continue;
    // What the lead said to a member is a reply in that member's thread.
    const split = item.kind === "agent_message" ? asides.get(item.seq) : null;
    if (split && !split.rest) continue;
    if (item.kind === "user_message") {
      flush();
      open(`turn\n${item.turn}\n${item.seq}`, "turn");
      turn.dataset.turn = item.turn;
      turns.set(item.turn, turn);
      // A turn Orochi wrote to hand the helpers' results back is not the person's: one line
      // naming whose reports it carries, each a way into that thread.
      // What the person said into a turn that was running is theirs, whoever began the turn.
      const origin = item.data?.steered ? null : item.turn_origin;
      // A routine's wake, or the greeting asked of an assistant just turned on, is Orochi's
      // text, not something anyone said: what it produced is the reply under it.
      if (origin === "routine" || origin === "greeting" || origin === "persist" || origin === "brain_result" || origin === "brain_event" || origin === "brain_escalation") {
        voice = null;
        continue;
      }
      if (origin === "background" || origin === "merge" || origin === "mail") {
        turn.append(drawnFrom(`reports\n${item.seq}`, [origin, item.text, assigned], () => reportsLine(origin, item.text, thread, said)));
        voice = null;
        continue;
      }
      const brainHandoff = ["project_launch", "brain_dispatch", "brain_team", "brain_follow_up", "brain_answer"].includes(origin);
      const who = brainHandoff ? "Orochi Brain" : "you";
      turn.append(
        // A press of a surface's button is the person's message with the action under it.
        keptPost(`asked\n${item.seq}`, { ...target(`i:${item.seq}`), who, at: item.at, text: A2UI.spoken(item.text), mine: who === "you", files: sentFiles(item), reactions: item.data?.reactions }, false),
      );
      voice = who;
      continue;
    }
    if (item.kind === "brain_check_report" && item.data?.updates?.length) {
      flush();
      end();
      open(`turn\n${item.turn}\n${item.seq}`, "turn");
      turn.dataset.turn = item.turn;
      turn.append(drawnFrom(`report\n${item.seq}`, item, () => brainCheckReport(item)));
      turn = null;
      voice = null;
      continue;
    }
    if (!turn) open(`loose\n${item.seq}`);
    if (item.kind === "thought" || item.kind === "tool_call") {
      pending.push(item);
      continue;
    }
    // Why a turn ended without its work is not a note on how the route was chosen: it is said
    // in the open, where the reply would have been.
    if (item.kind === "note" && item.status === "failed") {
      flush();
      fresh(item);
      end();
      turn.append(drawnFrom(`trouble\n${item.seq}`, item.text, () => trouble(item)));
      voice = null;
      continue;
    }
    if (item.kind === "note" || item.kind === "unavailable") {
      // One with no seat that belongs to an older turn than the block it would land in was a
      // member's, continued later, recorded before notes named their seat: not this block's.
      if (item.lane == null && turn?.dataset?.turn !== item.turn) continue;
      notes.push(item);
      continue;
    }
    if ((item.kind === "project_launch" && item.data?.launch) || (item.kind === "brain_action" && item.data?.title)) {
      flush();
      fresh(item);
      end();
      const project = item.kind === "brain_action" && state.navigationProjects.find((row) => row.id === item.data.project);
      (turns.get(item.turn) || turn).append(drawnFrom(`card\n${item.seq}`, [item, project], () =>
        item.kind === "brain_action" ? brainActionCard(item) : projectLaunchCard(item)));
      voice = null;
      continue;
    }
    // An attempt that failed and was followed by another: what it said is almost always the
    // provider explaining itself, and reading that as the agent's own words is how a usage
    // limit came to look like something an agent had decided to say.
    if (item.failed && item.text) {
      flush();
      end();
      if (!turn) open(`loose\n${item.seq}`);
      turn.append(aside([item], `attempt\n${item.seq}`, t("an attempt that failed, and what it said")));
      voice = null;
      continue;
    }
    flush();
    if (item.kind === "route") {
      const d = item.data || {};
      traced(drawnFrom(`route\n${item.seq}`, d, () => chip(item)), { route: [d.agent, d.model, d.reasoning].filter(Boolean).join(" · ") });
    } else if (item.kind === "agent_message") {
      fresh(item);
      end();
      const report = reports.has(item);
      const who = directReply || report ? item.member : "lead";
      const work = who === "lead" ? duty(item.role) : "";
      const node = keptPost(
        `reply\n${item.seq}`,
        {
          ...target(`i:${item.seq}`), who, duty: work, model: item.model, at: item.at, text: report ? brief(withoutStatus(item.text)) : withoutStatus(split?.rest || item.text),
          agent: item.agent, provider: item.provider, openMember: report && item.member,
          // Only what it names: a picture arriving is no reason to draw the turn's other posts again.
          shown: (mediaByTurn.get(item.turn) || []).filter((name) => item.text.includes(name)),
        },
        voice === who && doing === work && !report,
      );
      if (report) node.dataset.report = "true";
      turn.append(node);
      voice = who;
      doing = work;
    }
    else if (item.kind === "checks") {
      fresh(item);
      end();
      turn.append(drawnFrom(`checks\n${item.seq}`, item.data, () => checks(item)));
    } else if (item.kind === "media") {
      fresh(item);
      end();
      turn.append(mediaFigure(item, thread.thread.id));
    } else if (item.kind === "surface" && item.data?.components && surfaceAt.get(item.data.surfaceId) === item.seq) {
      fresh(item);
      end();
      turn.append(keptSurface(item, item.seq > lastSaid));
    }

  }
  flush();
  // Under each finished turn: how long it took and when it ended, what it changed, and how
  // much of the agent's context it left in use.
  const running = thread.running_turn === undefined
    ? (thread.thread.status === "working" ? thread.items.at(-1)?.turn : null)
    : thread.running_turn;
  for (const [id, node] of turns) {
    if (id === running) continue;
    // A member continued later sits under the turn it first ran in; its work is not that turn's.
    const own = workByTurn.get(id) || [];
    if (own.length < 2) continue;
    const first = own[0].at;
    const last = own.at(-1).at;
    // A message that sat before anything took it up was waiting, not being worked on: one
    // that waited 36 minutes for a host read as 37 minutes of work. Choosing a route is work,
    // so only a gap of a minute or more before the first thing done is taken out and named.
    const begun = own.find((i) => i.kind !== "user_message")?.at ?? first;
    const waited = begun - first >= 60000 ? begun - first : 0;
    const waitedFor = waited ? ` · ${t("waited")} ${span(waited)}` : "";
    const finish = logins.turns.has(id) ? hhmm(last) : `${t("done")} ${hhmm(last)}`;
    const worked = `${t("Worked for")} ${span(last - first - waited)}${waitedFor} · ${finish}`;
    const files = filesByTurn.get(id) || 0;
    const context = own.filter((i) => i.kind === "context").at(-1)?.data;
    node.append(drawnFrom(`foot\n${id}`, [worked, files, context], () => turnFoot(worked, files, context)));
  }
  // Sending starts a process, which has to find its agents and choose one before anything it
  // says can be written down. That is the longest a person waits with nothing to read, so the
  // window says what is happening rather than sitting still.
  const starting = running || (thread.thread.status === "queued" ? thread.items.at(-1)?.turn : null);
  const steps = starting && ["working", "queued"].includes(thread.thread.status) ? startSteps(thread, starting) : null;
  if (steps && thread.items.every((i) => i.turn === starting)) {
    // A conversation's first message waits longest, on several things one after another.
    const rows = [...(openedWith.get(thread.thread.id) || []), ...steps];
    const live = frame("live", "live-turn");
    live.append(...drawnFrom("steps", rows, () => {
      const card = text("div", "setup-steps start-steps");
      card.append(...stepRows(rows));
      return [card, text("p", "start-hint", t("You can send more messages while you wait."))];
    }));
    if (!turn) open("loose\nlive");
    turn.append(live);
  } else if (thread.thread.carrying) {
    // A turn that failed or left work is taken up again by Orochi itself; until that turn
    // begins nothing else on the page says so, and it read as a stop.
    const live = frame("live", "live-turn");
    const words = carried("carrying-words", () => text("span", null, ""));
    setText(words, t("Orochi is deciding how to carry this on…"));
    live.append(carried("carrying-mark", () => drawn("loader", "state")), words);
    if (!turn) open("loose\nlive");
    turn.append(live);
  } else if (thread.thread.status === "working") {
    // The one doing the work is the line that says the turn is under way; everyone else in the
    // room is in the team pane, and a team of a dozen is not a dozen lines above the composer.
    const room = thread.seats.filter((s) => s.turn === running && !["done", "failed", "cancelled"].includes(s.state));
    const seats = room.filter((s) => !s.background).slice(0, 1);
    const live = frame("live", "live-turn");
    if (!seats.length && !room.length) {
      // A stopped sandbox VM is most of the wait when there is one: the turn says so in a note
      // (`scheduler::SANDBOX_STARTING`), and the line says it in place of the generic one.
      const vm = thread.items.some((i) => i.turn === running && i.kind === "note" && i.text?.startsWith("starting the sandbox VM"));
      const now = steps?.find((s) => s.state === "running");
      const words = carried("starting-words", () => text("span", null, ""));
      setText(words, vm ? t("Starting the sandbox VM…") : now ? `${t(now.label)}…` : t("Starting the agent…"));
      live.append(carried("starting-mark", () => drawn("loader", "state")), words);
    } else {
      // A quiet chat can still have a tool or a check running. Only show the age of the
      // last update when no such activity explains the wait.
      const said = thread.items.filter((i) => i.turn === running && i.at);
      const first = said[0]?.at;
      const last = said.findLast((i) => i.kind !== "user_message")?.at;
      for (const seat of seats) {
        const name = memberLabel(seat.member || (seat.lead ? "lead" : seat.role));
        const work = seat.lead && !seat.member ? duty(seat.role) : "";
        const row = drawnFrom("at-work", [seat.role, name, work], () => {
          const made = text("div", "at-work");
          made.append(drawn("loader", "state"), mark(seat.role), text("span", "name", name));
          if (work) made.append(text("span", "duty", work));
          made.what = text("span", "what", "");
          made.clock = text("span", "clock");
          made.append(made.what, made.clock);
          return made;
        });
        const checking = seat.state === "checking";
        const check = checking ? said.findLast((i) => i.kind === "stage" && i.text === "checking" && i.seat_id === seat.seat_id) : null;
        const doing = !checking && seat.doing?.split("\n")[0];
        if (checking) {
          const { name: checkName, index, total, timeout_secs: limit } = check?.data || {};
          const label = CHECK_LABELS.get(checkName);
          setText(row.what, [t(AT.checking), label ? t(label) : checkName, total > 1 && `${index}/${total}`].filter(Boolean).join(" · "));
          row.clock.title = limit > 0 ? t("Check time limit: {time}").replace("{time}", span(limit * 1000)) : "";
        } else {
          setText(row.what, seat.peer_status || doing || t(AT[seat.state] || seat.state));
          row.clock.title = "";
        }
        row.clock.dataset.since = first ? String(first) : "";
        row.clock.dataset.last = !checking && !doing && last ? String(last) : "";
        row.clock.dataset.checkSince = check?.at ? String(check.at) : "";
        liveClock(row.clock);
        live.append(row);
        if (doing && seat.peer_status) live.append(drawnFrom("now", doing, () => text("div", "now", `${t("now")}: ${doing}`)));
      }
    }
    if (!turn) open("loose\nlive");
    turn.append(live);
  }
  // A member the person is talking to directly answers like anyone in a chat: a line saying it
  // is replying, where its answer will appear, and not a background job.
  const direct = new Map(
    thread.seats.filter((s) => s.origin === "user-channel" || s.origin === "user-thread").map((s) => [s.seat_id, s]),
  );
  // Hosts may deliver a seat before its assignment, or after the assignment
  // has scrolled out of the loaded history. Keep its thread reachable.
  for (const work of working.values()) {
    if (!barred.has(lowered(work.name))) page.append(threadBar(thread, work.name, said, work));
  }
  // One that has the turn itself is on the live line already.
  for (const live of mine.filter((l) => l.background && direct.get(l.seat_id)?.origin === "user-channel")) {
    page.append(keptReplying(direct.get(live.seat_id), live, thread));
  }
  // Capture the displayed turn, so an old button cannot stop a later request.
  const requestTurn = thread.running_turn;
  const requestThread = thread.thread.id;
  if (requestTurn && mine.some((seat) => !seat.lead && seat.turn === requestTurn && !(direct.has(seat.seat_id) && !seat.background))) {
    page.append(drawnFrom("stop-request", [requestThread, requestTurn], () => {
      const stopRequest = text("button", null, t("Stop everyone on this request"));
      stopRequest.type = "button";
      stopRequest.addEventListener("click", async () => {
        const stopped = await call("stop_request", { thread: requestThread, turn: requestTurn });
        if (stopped === false) report(t("This request is no longer running or has already been stopped."));
      });
      return stopRequest;
    }));
  }
  if (!requestTurn && working.size > 1) {
    const id = thread.thread.id;
    page.append(drawnFrom("stop-members", id, () => {
      const stop = text("button", "link", t("Stop all"));
      stop.type = "button";
      stop.addEventListener("click", () => call("stop_seat", { thread: id, seat: null }));
      return stop;
    }));
  }
  // Only CLI child tasks are background agents. Always identify their parent.
  const children = mine.flatMap((live) => tasksOf(live).map((task) => ({
    owner: memberLabel(live.lead ? "lead" : seatsById.get(live.seat_id)?.member || live.role),
    title: task.title?.replace(/^Task:\s*/, ""), doing: doingNow(task), since: since(task.started_at),
  })));
  if (children.length) page.append(drawnFrom("children", children, () => {
    const block = text("div", "seats-block");
    for (const task of children) {
      const row = text("div", "row");
      row.append(drawn("loader", "state"), text("span", "name", task.owner),
        text("span", "title", [t("sub-agent"), task.title, task.doing].filter(Boolean).join(" · ")),
        text("span", "since", task.since));
      block.append(row);
    }
    return block;
  }));
  for (const prompt of state.prompts.filter((p) => p.thread_id === thread.thread.id)) {
    const from = prompt.role ? seatLabel(threadRow(prompt.thread_id), prompt.role, prompt.lead) : null;
    page.append(drawnFrom(`ask\n${prompt.id}`, [prompt, from], () => askCard(prompt)));
  }
  // The assistant's own bar and proposals are `drawResident`'s, which comes after.
  const resident = (name) => (opened ? [] : [...host.children].filter((child) => child.classList.contains(name)));
  page.kids = [...resident("resident-bar"), ...page.kids, ...resident("resident-proposals")];
  page.settle();
  const above = earlierAt?.id === thread.thread.id ? earlierAt : null;
  earlierAt = null;
  follow(host, above ? false : stick, above ? null : newLine, opened);
  if (above) host.scrollTop = above.top + (host.scrollHeight - above.height);
}

/// Elapsed time, changes and context usage for a completed turn.
function turnFoot(worked, files, context) {
  const foot = text("div", "turn-foot");
  foot.append(drawn("clock"), text("span", null, worked));
  if (files) {
    const link = text("button", "files", `${files} ${t(files === 1 ? "file changed" : "files changed")}`);
    link.type = "button";
    link.addEventListener("click", () => {
      state.scope = "turn";
      showPane("changes");
    });
    foot.append(link);
  }
  if (context?.used && context?.size) {
    const share = Math.round((context.used / context.size) * 100);
    foot.append(text("span", "context", `${t("context")} ${Math.round(context.used / 1000)}k / ${Math.round(context.size / 1000)}k (${share}%)`));
  }
  return foot;
}

const keptPost = (slot, voice, run) => drawnFrom(slot, [voice, run], () => post(voice, run));
const keptSurface = (item, live) =>
  drawnFrom(`surface\n${item.data.surfaceId}\n${item.seq}`, [item.data, live], () => surface(item, live));
const keptReplying = (seat, live, thread) =>
  drawnFrom(`replying\n${live.seat_id}`, [seat.member || seat.role, live.agent, live.provider, live.model], () => replying(seat, live, thread));

/// Brief pauses need only the elapsed time. A long pause merits the time of the last update.
const UPDATE_AGE_MS = 2 * 60 * 1000;
const CHECK_LABELS = new Map([
  ["tests", "Tests"], ["test", "Tests"], ["typecheck", "Type check"], ["lint", "Lint"],
  ["build", "Build"], ["git_diff", "Working-tree diff"], ["git_staged_diff", "Staged diff"],
]);

/// What a turn waits for before its agent says anything, in the order it happens. `sandbox` is
/// listed only once it has begun: most conversations have none.
/// What a helper that has not begun says it does (`v_roster`): Orochi's words, not an agent's.
const WAITS = "Waiting for free memory";
const doingNow = (seat) => (seat?.doing === WAITS ? t(WAITS) : (seat?.doing || "").split("\n")[0]);

const START_STEPS = [
  ["open", "Preparing the conversation"],
  ["reading", "Reading the request"],
  ["memory", "Waiting for free memory"],
  ["sandbox", "Preparing the sandbox"],
  ["agents", "Choosing the agent"],
  ["start", "Starting the agent"],
];

/// Which rows are a turn's own: its lead's, and those of a member the turn was given to in the
/// lead's place (`decision::dispatch`), whose seat is the turn's and no background job. A seat
/// beside it, a helper and a member answering on the side are not. The phone's copy is `turnsOwn`
/// in `mobile/packages/core/src/timeline.ts`; keep them alike.
const inCharge = (s) => !s.lead && !s.background && s.origin === "user-channel";
function turnsOwn(thread) {
  const given = new Set(thread.seats.filter(inCharge).map((s) => `${s.turn}/${s.ordinal}`));
  return (item) => (!item.member && !(item.lane > 0)) || given.has(`${item.turn}/${item.lane}`);
}

/// Where `turn` is in that wait, or null once its lead has said or done anything (or the wait
/// ended in trouble). Each step ends where the next began. The phone's copy is `startSteps` in
/// `mobile/packages/core/src/timeline.ts`; keep them alike.
function startSteps(thread, turn) {
  if (thread.seats.some((s) => s.turn === turn && (s.lead || inCharge(s)) && (s.doing || s.peer_status || s.state === "checking"))) return null;
  const own = turnsOwn(thread);
  const items = thread.items.filter((i) => i.turn === turn && own(i));
  const asked = items.find((i) => i.kind === "user_message")?.at;
  if (!asked) return null;
  if (items.some((i) => ["agent_message", "thought", "tool_call", "plan", "media", "surface", "checks"].includes(i.kind) ||
    (i.kind === "note" && i.status === "failed"))) return null;
  const begun = new Map([["open", asked]]);
  for (const i of items) if (i.kind === "stage" && !begun.has(i.text)) begun.set(i.text, i.at);
  // A stopped VM is most of that wait, and is said as what it is.
  const vm = items.find((i) => i.kind === "note" && i.text?.startsWith("starting the sandbox VM"));
  if (vm && !begun.has("sandbox")) begun.set("sandbox", vm.at);
  const route = items.find((i) => i.kind === "route");
  if (route) begun.set("start", route.at);
  const known = START_STEPS.filter(([key]) => begun.has(key));
  const last = START_STEPS.indexOf(known.at(-1));
  return START_STEPS.flatMap(([key, label], index) => {
    if (begun.has(key)) {
      const next = known[known.findIndex(([k]) => k === key) + 1];
      const detail = key === "start" ? route.data?.agent : "";
      return [{ key, label: key === "sandbox" && vm && !next ? "Starting the sandbox VM…" : label, detail, from: begun.get(key), to: next ? begun.get(next[0]) : null, state: next ? "done" : "running" }];
    }
    return index > last && key !== "sandbox" && key !== "memory" ? [{ key, label, state: "pending" }] : [];
  });
}

/// The rows of a wait: what is done and how long it took, what is running, what is to come.
function stepRows(steps) {
  return steps.map((step) => {
    const row = text("div", `setup-step ${step.state}`);
    const sign = text("span", "mark");
    if (step.state === "done") sign.append(drawn("check"));
    const clock = text("span", "clock");
    if (step.state === "running") {
      clock.dataset.since = String(step.from);
      liveClock(clock);
    } else if (step.state === "done" && step.to - step.from >= 1000) {
      clock.textContent = span(step.to - step.from);
    }
    row.append(sign, text("span", "name", step.detail ? `${t(step.label)} · ${step.detail}` : t(step.label)), clock);
    return row;
  });
}

/// What the window did itself to open a conversation, by thread: its worktree and its sandbox
/// are made before there is a conversation to record them in.
const openedWith = new Map();

/// Update the live clock without redrawing the turn or moving focus.
function liveClock(node) {
  const now = Date.now();
  if (node.dataset.checkSince) {
    node.textContent = t("Check elapsed: {time}").replace("{time}", span(now - Number(node.dataset.checkSince)));
    return;
  }
  const parts = [];
  if (node.dataset.since) parts.push(span(now - Number(node.dataset.since)));
  const age = node.dataset.last ? now - Number(node.dataset.last) : 0;
  if (age >= UPDATE_AGE_MS) {
    parts.push(t("Last update {time} ago").replace("{time}", span(age)));
  }
  node.textContent = parts.join(" · ");
}

/// Lucide, inlined: a window that runs offline fetches nothing, and a face would be a lie —
/// nobody here has one. What is drawn is the job: a terminal for the one doing the work, an
/// eye for the one reading it, a compass for the one shaping it.
const ICONS = {
  arrowBack: ["m12 19-7-7 7-7", "M19 12H5"],
  arrowForward: ["M5 12h14", "m12 5 7 7-7 7"],
  calendar: ["rect:3,4,18,18", "M16 2v4", "M8 2v4", "M3 10h18"],
  camera: ["M14.5 4h-5L7 7H4a2 2 0 0 0-2 2v9a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2V9a2 2 0 0 0-2-2h-3z", "circle:12,13,3"],
  download: ["M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4", "m7 10 5 5 5-5", "M12 15V3"],
  upload: ["M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4", "m17 8-5-5-5 5", "M12 3v12"],
  heart: ["M20.8 4.6a5.5 5.5 0 0 0-7.8 0L12 5.7l-1-1.1a5.5 5.5 0 0 0-7.8 7.8l1 1L12 21.2l7.8-7.8 1-1a5.5 5.5 0 0 0 0-7.8z"],
  heartOff: ["M20.8 4.6a5.5 5.5 0 0 0-7.8 0L12 5.7l-1-1.1a5.5 5.5 0 0 0-7.8 7.8l1 1L12 21.2l7.8-7.8 1-1a5.5 5.5 0 0 0 0-7.8z", "M3 3l18 18"],
  help: ["circle:12,12,10", "M9.1 9a3 3 0 0 1 5.8 1c0 2-3 3-3 3", "M12 17h.01"],
  home: ["m3 9 9-7 9 7v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z", "M9 22V12h6v10"],
  info: ["circle:12,12,10", "M12 16v-4", "M12 8h.01"],
  mapPin: ["M20 10c0 6-8 12-8 12s-8-6-8-12a8 8 0 0 1 16 0z", "circle:12,10,3"],
  lock: ["rect:3,11,18,11", "M7 11V7a5 5 0 0 1 10 0v4"],
  lockOpen: ["rect:3,11,18,11", "M7 11V7a5 5 0 0 1 9.9-1"],
  mail: ["rect:2,4,20,16", "m22 7-10 5L2 7"],
  menu: ["M4 6h16", "M4 12h16", "M4 18h16"],
  moreVert: ["M12 5h.01", "M12 12h.01", "M12 19h.01"],
  bellOff: ["M18 8a6 6 0 0 0-12 0c0 7-3 7-3 9h18c0-2-3-2-3-9", "M10 21h4", "M3 3l18 18"],
  card: ["rect:2,5,20,14", "M2 10h20"],
  play: ["m6 3 14 9-14 9z"],
  stop: ["rect:5,5,14,14"],
  print: ["M6 9V2h12v7", "M6 18H4a2 2 0 0 1-2-2v-5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2v5a2 2 0 0 1-2 2h-2", "rect:6,14,12,8"],
  rewind: ["m11 19-9-7 9-7z", "m22 19-9-7 9-7z"],
  fastForward: ["m13 19 9-7-9-7z", "m2 19 9-7-9-7z"],
  skipNext: ["m5 4 10 8-10 8z", "M19 5v14"],
  skipPrevious: ["m19 20-10-8 10-8z", "M5 19V5"],
  send: ["m22 2-7 20-4-9-9-4z", "M22 2 11 13"],
  share: ["circle:18,5,3", "circle:6,12,3", "circle:18,19,3", "m8.6 13.5 6.8 4", "m15.4 6.5-6.8 4"],
  cart: ["circle:8,21,1", "circle:19,21,1", "M2 2h3l2.7 12.4a2 2 0 0 0 2 1.6h7.7a2 2 0 0 0 2-1.6L21 6H6"],
  star: ["m12 2 3.1 6.3 6.9 1-5 4.9 1.2 6.8-6.2-3.2-6.2 3.2L7 14.2 2 9.3l6.9-1z"],
  starOff: ["m12 2 3.1 6.3 6.9 1-5 4.9 1.2 6.8-6.2-3.2-6.2 3.2L7 14.2 2 9.3l6.9-1z", "M3 3l18 18"],
  eyeOff: ["M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7S2 12 2 12z", "circle:12,12,3", "M3 3l18 18"],
  volumeMute: ["M11 5 6 9H2v6h4l5 4z"],
  volumeDown: ["M11 5 6 9H2v6h4l5 4z", "M15.5 8.5a5 5 0 0 1 0 7"],
  volumeUp: ["M11 5 6 9H2v6h4l5 4z", "M15.5 8.5a5 5 0 0 1 0 7", "M19 5a9 9 0 0 1 0 14"],
  volumeOff: ["M11 5 6 9H2v6h4l5 4z", "m22 9-6 6", "m16 9 6 6"],
  bell: ["M18 8a6 6 0 0 0-12 0c0 7-3 7-3 9h18c0-2-3-2-3-9", "M10 21h4"],
  // The person: solid, unlike any agent, and the same shape as the phone's (ui/people/WhoFace.tsx).
  you: ["circle:12,9,4.4", "M3.5 24c0-5.2 3.6-8.4 8.5-8.4s8.5 3.2 8.5 8.4z"],
  user: ["M19 21v-2a4 4 0 0 0-4-4H9a4 4 0 0 0-4 4v2", "circle:12,7,4"],
  terminal: ["m4 17 6-6-6-6", "M12 19h8"],
  phone: ["M7 2h10a2 2 0 0 1 2 2v16a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2z", "M11 18h2"],
  globe: ["circle:12,12,10", "M2 12h20", "M12 2a15.3 15.3 0 0 1 4 10 15.3 15.3 0 0 1-4 10 15.3 15.3 0 0 1-4-10 15.3 15.3 0 0 1 4-10z"],
  columns: ["rect:3,3,18,18", "M12 3v18"],
  eye: ["M2 12s3.6-7 10-7 10 7 10 7-3.6 7-10 7-10-7-10-7z", "circle:12,12,3"],
  compass: ["m16.24 7.76-2.12 6.36-6.36 2.12 2.12-6.36z", "circle:12,12,10"],
  search: ["circle:11,11,8", "m21 21-4.3-4.3"],
  users: ["M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2", "circle:9,7,4", "M22 21v-2a4 4 0 0 0-3-3.87"],
  message: ["M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z"],
  bot: ["M12 8V4H8", "rect:4,8,16,12", "M2 14h2", "M20 14h2", "M15 13v2", "M9 13v2"],
  folder: ["M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2z"],
  "chevron-up": ["m18 15-6-6-6 6"],
  "chevron-right": ["m9 18 6-6-6-6"],
  "chevron-down": ["m6 9 6 6 6-6"],
  x: ["M18 6 6 18", "m6 6 12 12"],
  minus: ["M5 12h14"],
  ellipsis: ["circle:12,12,1", "circle:19,12,1", "circle:5,12,1"],
  github: ["M9 22v-3.5c-3 .8-4-.6-4.7-2-.4-.8-1.1-1.2-1.8-1.5", "M15 22v-3.5c0-1-.3-2-1-2.5 4-.5 7-2 7-7 0-1.6-.6-3-1.6-4 .2-.9.2-2.1-.4-3.2-1.4 0-3 .8-4 1.5a14 14 0 0 0-6 0C8 2.6 6.4 1.8 5 1.8 4.4 3 4.4 4.1 4.6 5A5.8 5.8 0 0 0 3 9c0 5 3 6.5 7 7-.7.5-1 1.5-1 2.5"],
  "circle-dot": ["circle:12,12,10", "circle:12,12,1"],
  alert: ["circle:12,12,10", "M12 8v4", "M12 16h.01"],
  check: ["M20 6 9 17l-5-5"],
  plus: ["M5 12h14", "M12 5v14"],
  clock: ["circle:12,12,10", "M12 6v6l4 2"],
  pause: ["rect:6,4,4,16", "rect:14,4,4,16"],
  circle: ["circle:12,12,10"],
  dot: ["circle:12,12,4"],
  loader: ["M12 2v4", "m16.2 7.8 2.9-2.9", "M18 12h4", "m16.2 16.2 2.9 2.9", "M12 18v4", "m4.9 19.1 2.9-2.9", "M2 12h4", "m4.9 4.9 2.9 2.9"],
  "git-branch": ["M6 3v12", "circle:18,6,3", "circle:6,18,3", "M18 9a9 9 0 0 1-9 9"],
  "log-in": ["M15 3h4a2 2 0 0 1 2 2v14a2 2 0 0 1-2 2h-4", "m10 17 5-5-5-5", "M15 12H3"],
  "log-out": ["M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4", "m16 17 5-5-5-5", "M21 12H9"],
  activity: ["M22 12h-4l-3 9L9 3l-3 9H2"],
  file: ["M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z", "M14 2v4a2 2 0 0 0 2 2h4"],
  paperclip: ["m21.44 11.05-9.19 9.19a6 6 0 0 1-8.49-8.49l8.57-8.57A4 4 0 1 1 18 8.84l-8.59 8.57a2 2 0 0 1-2.83-2.83l8.49-8.48"],
  image: ["rect:3,3,18,18", "circle:9,9,2", "m21 15-3.09-3.09a2 2 0 0 0-2.82 0L6 21"],
  link: ["M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71", "M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"],
  refresh: ["M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8", "M21 3v5h-5", "M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16", "M8 16H3v5"],
  "arrow-left": ["m12 19-7-7 7-7", "M19 12H5"],
  "arrow-right": ["M5 12h14", "m12 5 7 7-7 7"],
  "external-link": ["M15 3h6v6", "M10 14 21 3", "M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6"],
  maximize: ["M15 3h6v6", "M9 21H3v-6", "M21 3l-7 7", "M3 21l7-7"],
  ban: ["circle:12,12,10", "m4.9 4.9 14.2 14.2"],
  hexagon: ["M21 16V8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16z"],
  // The context menus' verbs.
  pencil: ["M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z", "m15 5 4 4"],
  pin: ["M12 17v5", "M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h12a1 1 0 0 0 1-1v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z"],
  "pin-off": ["M12 17v5", "M15 9.34V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H7.89", "m2 2 20 20", "M9 9v1.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16a1 1 0 0 0 1 1h11"],
  trash: ["M3 6h18", "M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6", "M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2", "M10 11v6", "M14 11v6"],
  archive: ["rect:2,3,20,5", "M4 8v11a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8", "M10 12h4"],
  "archive-restore": ["rect:2,3,20,5", "M4 8v11a2 2 0 0 0 2 2h2", "M20 8v11a2 2 0 0 1-2 2h-2", "m9 15 3-3 3 3", "M12 12v9"],
  "eye-off": ["M10.733 5.076a10.744 10.744 0 0 1 11.205 6.575 1 1 0 0 1 0 .696 10.747 10.747 0 0 1-1.444 2.49", "M14.084 14.158a3 3 0 0 1-4.242-4.242", "M17.479 17.499a10.75 10.75 0 0 1-15.417-5.151 1 1 0 0 1 0-.696 10.75 10.75 0 0 1 4.446-5.143", "m2 2 20 20"],
  copy: ["rect:8,8,14,14", "M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"],
  "folder-open": ["m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2"],
  box: ["M21 8a2 2 0 0 0-1-1.73l-7-4a2 2 0 0 0-2 0l-7 4A2 2 0 0 0 3 8v8a2 2 0 0 0 1 1.73l7 4a2 2 0 0 0 2 0l7-4A2 2 0 0 0 21 16Z", "m3.3 7 8.7 5 8.7-5", "M12 22V12"],
  square: ["rect:5,5,14,14"],
  // The sidebar's own pages.
  sparkles: ["M9.937 15.5A2 2 0 0 0 8.5 14.063l-6.135-1.582a.5.5 0 0 1 0-.962L8.5 9.936A2 2 0 0 0 9.937 8.5l1.582-6.135a.5.5 0 0 1 .963 0L14.063 8.5A2 2 0 0 0 15.5 9.937l6.135 1.581a.5.5 0 0 1 0 .964L15.5 14.063a2 2 0 0 0-1.437 1.437l-1.582 6.135a.5.5 0 0 1-.963 0z", "M20 3v4", "M22 5h-4", "M4 17v2", "M5 18H3"],
  building: ["M6 22V4a2 2 0 0 1 2-2h8a2 2 0 0 1 2 2v18Z", "M6 12H4a2 2 0 0 0-2 2v6a2 2 0 0 0 2 2h2", "M18 9h2a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-2", "M10 6h4", "M10 10h4", "M10 14h4", "M10 18h4"],
  settings: ["M12.22 2h-.44a2 2 0 0 0-2 2v.18a2 2 0 0 1-1 1.73l-.43.25a2 2 0 0 1-2 0l-.15-.08a2 2 0 0 0-2.73.73l-.22.38a2 2 0 0 0 .73 2.73l.15.1a2 2 0 0 1 1 1.72v.51a2 2 0 0 1-1 1.74l-.15.09a2 2 0 0 0-.73 2.73l.22.38a2 2 0 0 0 2.73.73l.15-.08a2 2 0 0 1 2 0l.43.25a2 2 0 0 1 1 1.73V20a2 2 0 0 0 2 2h.44a2 2 0 0 0 2-2v-.18a2 2 0 0 1 1-1.73l.43-.25a2 2 0 0 1 2 0l.15.08a2 2 0 0 0 2.73-.73l.22-.39a2 2 0 0 0-.73-2.73l-.15-.08a2 2 0 0 1-1-1.74v-.5a2 2 0 0 1 1-1.74l.15-.09a2 2 0 0 0 .73-2.73l-.22-.38a2 2 0 0 0-2.73-.73l-.15.08a2 2 0 0 1-2 0l-.43-.25a2 2 0 0 1-1-1.73V4a2 2 0 0 0-2-2z", "circle:12,12,3"],
  "square-pen": ["M12 3H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7", "M18.375 2.625a1 1 0 0 1 3 3l-9.013 9.014a2 2 0 0 1-.853.505l-2.873.84a.5.5 0 0 1-.62-.62l.84-2.873a2 2 0 0 1 .506-.852z"],
};

/// One drawing, wherever the window shows a picture. A character standing in for an icon is
/// whatever font the machine happens to have, at whatever weight, and never matches the ones
/// beside it.
function drawn(which, klass = "icon") {
  const host = text("span", klass);
  host.dataset.icon = which;
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  for (const [key, value] of Object.entries({
    viewBox: "0 0 24 24", fill: "none", stroke: "currentColor",
    "stroke-width": "2", "stroke-linecap": "round", "stroke-linejoin": "round",
  })) {
    svg.setAttribute(key, value);
  }
  for (const shape of ICONS[which] || ICONS.circle) {
    let node;
    if (shape.startsWith("circle:")) {
      const [cx, cy, r] = shape.slice(7).split(",");
      node = document.createElementNS("http://www.w3.org/2000/svg", "circle");
      node.setAttribute("cx", cx);
      node.setAttribute("cy", cy);
      node.setAttribute("r", r);
    } else if (shape.startsWith("rect:")) {
      const [x, y, w, h] = shape.slice(5).split(",");
      node = document.createElementNS("http://www.w3.org/2000/svg", "rect");
      for (const [key, value] of [["x", x], ["y", y], ["width", w], ["height", h], ["rx", "2"]]) {
        node.setAttribute(key, value);
      }
    } else {
      node = document.createElementNS("http://www.w3.org/2000/svg", "path");
      node.setAttribute("d", shape);
    }
    svg.append(node);
  }
  host.append(svg);
  return host;
}

/// Which drawing a name gets. A role says what a seat is for, so the role picks the icon.
function icon(name) {
  const role = name.toLowerCase();
  if (role === "you") return "you";
  if (role.includes("review")) return "eye";
  if (role.includes("architect") || role.includes("design")) return "compass";
  if (role.includes("research") || role.includes("investigat")) return "search";
  if (role.includes("partner") || role.includes("panel")) return "users";
  if (role.includes("facilitator") || role.includes("discuss")) return "message";
  if (
    role.includes("implement") || role.includes("fix") || role.includes("edit") ||
    role.includes("refactor") || role.includes("migrat") || role.includes("test") ||
    role.includes("writ")
  ) {
    return "terminal";
  }
  return "bot";
}

/// The drawing for a seat, in its own colour.
function mark(name) {
  const host = drawn(icon(name), "mark");
  host.dataset.tone = tone(name);
  return host;
}

/// One thing one voice said. Every voice is drawn this way — the person, the agent doing the
/// work, and the agents talking to each other — because they are all in the same conversation
/// and drawing them differently made it look like two.
function post(voice, run) {
  const node = text("div", "post");
  node.dataset.who = voice.who;
  node.dataset.tone = tone(voice.who);
  const brain = voice.who === "Orochi Brain" || (voice.who === "lead" && isBrain(state.resident?.name));
  if (brain) node.dataset.brainVoice = "true";
  if (voice.mine) node.dataset.mine = "true";
  if (run) {
    node.dataset.run = "true";
  } else {
    const who = text("div", brain && !voice.agent ? "who without-avatar" : "who");
    if (voice.agent) {
      const portrait = brain ? brainPortrait("brain-speaker", "orochi-brain-speaker.png") : null;
      who.append(person({ role: voice.who, agent: voice.agent, provider: voice.provider, model: voice.model, lead: voice.who === "lead" }, portrait));
    } else if (!brain) {
      who.append(mark(voice.who));
    }
    who.append(text("span", "name", brain ? "Orochi Brain" : voice.who === "lead" && state.resident ? state.resident.name : memberLabel(voice.who)));
    if (voice.duty) who.append(text("span", "duty", voice.duty));
    if (voice.to) who.append(text("span", "to", voice.to));
    if (voice.model) who.append(text("span", "model", voice.model));
    if (voice.at) who.append(text("span", "at", clock(voice.at)));
    if (voice.openMember) {
      const link = text("button", "login-thread");
      link.type = "button";
      link.title = t("Open {name}’s thread").replace("{name}", memberLabel(voice.openMember));
      link.setAttribute("aria-label", link.title);
      link.append(drawn("message"));
      link.addEventListener("click", () => showMember(voice.openMember));
      who.append(link);
    }
    node.append(who);
  }
  const body = text("div", "body");
  chipped = new Set((voice.mentions || []).flatMap((name) => [name, memberOf(name)?.display_name, givenIn(state.view?.thread, name)].filter(Boolean).map(lowered)));
  const inPost = voice.mine && voice.text ? sentInPost(voice.text) : { text: voice.text, files: [] };
  const files = [...(voice.files || []), ...inPost.files];
  previews = voice.mine ? null : previewsUnder(body, voice);
  body.append(voice.content || markdown(inPost.text));
  previews = null;
  chipped = new Set();
  if (files.length) body.append(sentRow(files));
  node.append(body);
  if (voice.reactions?.length) node.append(reactionsRow(voice.reactions));
  if ((voice.mentions || []).includes("you")) node.dataset.mentionsYou = "true";
  if (voice.root) {
    node.dataset.root = voice.root;
    const button = text("button", "message-reply", voice.count ? `${voice.count} ${t(voice.count === 1 ? "reply" : "replies")}` : "");
    button.type = "button";
    if (voice.count) button.dataset.count = "true";
    button.title = t("Reply in thread");
    button.setAttribute("aria-label", button.title);
    button.append(drawn("message"));
    // As in Slack: the button shown while the pointer is over a message opens its thread, and
    // a click on the message itself does nothing.
    button.addEventListener("click", (event) => { event.stopPropagation(); showMessage(voice); });
    node.append(button);
  }
  if (voice.text) menuOn(node, () => messageMenu(voice), { selectable: true });
  return node;
}

/// What the team put on the person's message, as in a chat: one chip an emoji, with who.
/// `orochi` is Orochi itself (the message was taken), `lead` the conversation's lead.
function reactionsRow(reactions) {
  const row = text("div", "reactions");
  const named = (by) => by === "orochi" ? "Orochi" : by === "lead" && state.resident ? state.resident.name : memberLabel(by);
  const grouped = new Map();
  for (const one of reactions) grouped.set(one.emoji, [...(grouped.get(one.emoji) || []), one]);
  for (const [emoji, all] of grouped) {
    const chip = text("span", "reaction");
    chip.append(text("span", "emoji", emoji), text("span", "by", all.map((one) => named(one.by)).join(", ")));
    chip.title = all.map((one) => `${named(one.by)} · ${clock(one.at)}`).join("\n");
    row.append(chip);
  }
  return row;
}

/// The files the person sent with a message, as media where the store keeps their bytes. A
/// pasted file is stored under its hash, so one sent before the hash was written down is found
/// by its path. The phone's copy is `sentFiles` in `mobile/packages/core/src/media.ts`.
function sentFile(file) {
  const name = file.name || String(file.path || "").split(/[\\/]/).pop();
  const pasted = /[\\/]uploads[\\/]([0-9a-f]{64})\.\w+$/.exec(file.path || "")?.[1];
  const kind = file.kind || (file.image ? "image" : mediaKind(name));
  const sha = file.sha || (kind && pasted) || null;
  // A pasted file has no name of its own, only its hash.
  return { ...file, name: /^[0-9a-f]{64}\./.test(name) ? "" : name, kind, sha, kept: true };
}
const sentFiles = (item) => (item.data?.attachments || []).map(sentFile);

/// A post to a member carries its files as lines of its text (`say_with`): those lines, and
/// the words without them.
function sentInPost(body) {
  const files = [];
  const words = body.replace(/\n\[(image|file): ([^\n]+)\](?=\n\[(?:image|file): |$)/g, (_, what, path) => {
    files.push(sentFile({ path, image: what === "image" }));
    return "";
  });
  return { text: words, files };
}

function sentRow(files) {
  const row = text("div", "sent-files");
  const thread = state.view?.thread?.id || state.thread;
  for (const file of files) {
    const label = file.name || t(file.kind === "image" ? "Image" : "File");
    const chip = () => {
      const node = text("span", "outgoing-file");
      if (file.path) node.title = file.path;
      node.append(drawn(file.image ? "image" : "file"), text("span", "name", label));
      if (file.bytes) node.append(text("span", "bytes", size(file.bytes)));
      return node;
    };
    if (!file.sha) {
      row.append(chip());
      continue;
    }
    row.append(carried(`sent\n${thread}\n${JSON.stringify(file)}`, () => sentFigure({ ...file, name: label }, thread, chip)));
  }
  return row;
}

function sentFigure(file, thread, chip) {
  const figure = text("figure", "media-card");
  figure.dataset.sha = file.sha;
  const media = mediaElement(file, thread);
  media.addEventListener("click", () => openMediaTab(file));
  // The bytes may be gone: what was sent is still named.
  media.addEventListener("error", () => figure.replaceChildren(chip()));
  figure.append(media);
  return figure;
}

/// What to call a seat. A mailbox peer is named after the directory it started in and four
/// random characters, which says nothing about who it is; what it is doing does.
const named = (line) => line.role || line.who;

function askCard(prompt) {
  const node = text("div", "ask");
  node.dataset.prompt = prompt.id;
  const head = text("h4");
  head.append(text("span", null, prompt.title));
  // A seat other than the lead is named, and why it is asking said: it reads only, and what
  // it wants to run can still write.
  if (prompt.lead === false && prompt.role) {
    head.append(text("span", "from", ` · ${t("from")} ${seatLabel(threadRow(prompt.thread_id), prompt.role, false)}`));
  }
  node.append(head);
  if (prompt.detail) node.append(text("code", null, prompt.detail));
  if (prompt.read_only && prompt.role) {
    node.append(text("p", "why", `${seatLabel(threadRow(prompt.thread_id), prompt.role, prompt.lead)} ${t("is read only · this command runs in your working tree")}`));
  }
  const row = text("div", "row");
  for (const [id, name] of prompt.options) {
    const button = document.createElement("button");
    button.className = "primary";
    button.textContent = t(name);
    button.addEventListener("click", () => answer(prompt.id, id));
    row.append(button);
  }
  const no = document.createElement("button");
  no.textContent = prompt.question ? t("Skip") : "No";
  no.addEventListener("click", () => answer(prompt.id, null));
  row.append(no);
  node.append(row);
  return node;
}

async function answer(prompt, option) {
  const saved = await call("answer", { prompt, option });
  if (saved && (option === "create" || option === "brain_apply")) {
    const thread = state.prompts.find((row) => row.id === prompt)?.thread_id;
    if (thread) await call("ensure_host", { thread });
  }
  if (state.thread) await call("see_mentions", { thread: state.thread });
  await refresh(true);
}

// Folder picker -------------------------------------------------------------
// Where the work happens is the one thing a window has to ask before anything else can be
// done. The folders offered are the ones already worked in, from a terminal or from here, so
// a repository is one click away; the last entry opens the system's own picker.
function folderLabel() {
  const thread = state.projects.flatMap((p) => p.threads).find((t) => t.id === state.thread);
  el("folder-name").textContent = thread ? thread.project : t("No folder");
}

/// How far the conversation takes each request (`types::Level`): the console's `/level`.
/// Its names stay English in every language, as Codex's own picker keeps them, but for the one
/// nobody has to think about; what each one does is said in the window's language.
const LEVELS = [
  ["light", "Light", "One agent, one pass: quick answers and small changes"],
  ["standard", "Auto", "What the request calls for, to its end if large"],
  ["thorough", "Thorough", "Always plan, do and review, with a reviewer alongside"],
  ["persistent", "Persistent", "Keep the team working until everything asked is done"],
];
const levelName = (name) => (name === "Auto" ? t(name) : name);

function showLevel(level) {
  const [key, label] = LEVELS.find(([k]) => k === level) || LEVELS[1];
  el("level-picker").dataset.level = key;
  el("level-name").textContent = levelName(label);
}

function closeLevels() {
  el("level-menu").hidden = true;
  el("level").setAttribute("aria-expanded", "false");
}

function openLevels() {
  const menu = el("level-menu");
  menu.replaceChildren(text("div", "head", t("How far should Orochi take each request?")));
  const current = el("level-picker").dataset.level || "standard";
  for (const [index, [key, label, describe]] of LEVELS.entries()) {
    const row = document.createElement("button");
    row.type = "button";
    row.setAttribute("role", "menuitemradio");
    row.setAttribute("aria-checked", String(key === current));
    const line = text("span", "row");
    line.append(text("span", "name", `${index + 1}. ${levelName(label)}`));
    if (key === current) line.append(drawn("check", "tick"));
    row.append(line, text("span", "where", t(describe)));
    row.addEventListener("click", async () => {
      closeLevels();
      if (!state.thread) return;
      showLevel(key);
      await call("set_level", { thread: state.thread, level: key });
    });
    menu.append(row);
  }
  menu.hidden = false;
  el("level").setAttribute("aria-expanded", "true");
}

function closeFolders() {
  el("folder-menu").hidden = true;
  el("folder").setAttribute("aria-expanded", "false");
}

async function openFolders() {
  const menu = el("folder-menu");
  menu.replaceChildren();
  const current = state.projects.flatMap((p) => p.threads).find((t) => t.id === state.thread);

  menu.append(text("div", "head", t("Recent")));
  for (const folder of state.folders) {
    const row = document.createElement("button");
    row.type = "button";
    row.append(text("span", "name", folder.name));
    row.append(text("span", "where", folder.root));
    if (current && current.project === folder.name) row.append(drawn("check", "tick"));
    row.addEventListener("click", () => startIn(folder.root));
    menu.append(row);
  }
  if (!state.folders.length) menu.append(text("div", "where", t("Nowhere yet.")));

  menu.append(text("div", "sep"));
  const pick = document.createElement("button");
  pick.type = "button";
  pick.append(text("span", "name", t("Open folder…")));
  pick.addEventListener("click", chooseFolder);
  menu.append(pick);

  menu.hidden = false;
  el("folder").setAttribute("aria-expanded", "true");
}

/// The system's own directory picker, so the window never asks anyone to type a path. It shows
/// this computer's folders, which are nowhere on another one.
function pickFolder() {
  if (PEER) {
    report(t(NOT_REMOTE));
    return Promise.resolve(null);
  }
  return window.__TAURI__.dialog.open({ directory: true, multiple: false, title: t("Choose a folder") });
}

async function chooseFolder() {
  const root = await pickFolder();
  if (root) await startIn(root);
}

const isMissing = (root) => state.projects.some((p) => p.root === root && p.missing);

/// `pinned`: the project was named by the person (its own "+", its menu), so the dialog
/// starts on it even when its folder is gone; otherwise a project that is gone is passed over.
async function startIn(root, worktree = false, pinned = false) {
  closeFolders();
  // A folder that is gone cannot be placed or worked in.
  if (isMissing(root)) return void (await askSpawn(root, null, worktree, pinned));
  const where = await call("placement", { root });
  // Where a conversation runs is chosen as it is created, for every folder.
  if (where?.options?.length) return void (await askSpawn(root, where, worktree));
  await openThreadIn(root, worktree);
}

/// `worktree`: in a worktree of Orochi's own, on its own branch, removed with its last thread.
async function openThreadIn(root, worktree = false) {
  if (isMissing(root)) return void (await askSpawn(null, null, worktree));
  const id = await call("new_thread", worktree ? { root, worktree } : { root });
  if (!id) return;
  await adoptIssue(id);
  state.thread = id;
  await refresh(true);
}

/// Adds a folder as a project, with no thread and no sandbox, and shows it in the list.
/// Resolves false, after saying why, when the core refused.
async function addProjectAt(root) {
  try {
    await invoke("add_project", { root });
  } catch (error) {
    report(String(error));
    return false;
  }
  await refresh(false);
  const project = state.projects.find((p) => p.root === root);
  if (project) {
    state.open.delete(`closed:${project.id}`);
    remember("open", [...state.open]);
    drawSidebar();
  }
  return true;
}

/// The "+" by Projects can register a folder or start a conversation from a GitHub template.
function addProject() {
  closeFolders();
  if (PEER) return void report(t(NOT_REMOTE));
  const dialog = el("newproject");
  const field = el("newproject-root");
  const parentField = el("newproject-parent");
  const go = el("newproject-go");
  const existingMode = el("newproject-existing");
  const templateMode = el("newproject-template");
  const publicToggle = el("newproject-public");
  const publicFields = el("newproject-public-fields");
  const publicQuery = el("newproject-public-query");
  const publicStatus = el("newproject-public-status");
  const query = el("newproject-query");
  const find = el("newproject-find");
  const results = el("newproject-results");
  const accountResults = el("newproject-account-results");
  const sharedResults = el("newproject-shared-results");
  const searchResults = el("newproject-search-results");
  const status = el("newproject-status");
  const statusAction = el("newproject-status-action");
  const name = el("newproject-name");
  const prompt = el("newproject-prompt");
  const path = el("newproject-path");
  const error = el("newproject-error");
  const close = el("newproject-close");
  const cancel = el("newproject-cancel");
  let fromTemplate = true;
  let publicOpen = false;
  let existingRoot = null;
  let parent = null;
  let template = null;
  let clonedRoot = null;
  let thread = null;
  let progress = "";
  let searching = false;
  let settled = false;
  let publicTerm = "";
  let publicTemplates = null;
  let publicError = "";
  let account = { status: "loading" };
  let signingIn = false;

  for (const [id, label] of Object.entries({
    title: "New project", label: "Project", existing: "Add an existing folder…", template: "Back to templates",
    "public-label": "Explore public templates", "query-label": "My templates", find: "Search", "parent-label": "Save in",
    "name-label": "Folder name", "prompt-label": "What do you want to build?",
    place: "The conversation runs on this computer.", cancel: "Cancel",
  })) el(`newproject-${id}`).textContent = t(label);
  close.replaceChildren(drawn("x"));
  close.setAttribute("aria-label", t("Close"));
  prompt.placeholder = t("Build an app to keep track of books I’ve read.");
  publicToggle.replaceChildren(el("newproject-public-label"), drawn("chevron-down", "icon"));
  publicQuery.setAttribute("aria-label", t("Search public templates"));
  publicQuery.placeholder = t("Search by name or paste a GitHub URL");
  query.placeholder = t("Filter your templates");
  query.value = publicQuery.value = name.value = prompt.value = "";
  status.hidden = statusAction.hidden = results.hidden = error.hidden = true;
  accountResults.replaceChildren();
  sharedResults.replaceChildren();
  searchResults.replaceChildren();

  const folderChoice = (node, root) => {
    const shown = text("span", "choice");
    shown.append(drawn("folder", "icon"), text("span", "name", root || t("Choose a folder…")));
    node.replaceChildren(shown);
    node.className = root ? "select" : "select empty";
    node.title = root || "";
  };
  const draw = () => {
    const busy = Boolean(progress);
    const fixed = busy || Boolean(clonedRoot);
    publicToggle.setAttribute("aria-expanded", String(publicOpen));
    publicFields.hidden = !publicOpen;
    el("newproject-existing-fields").hidden = fromTemplate;
    el("newproject-template-fields").hidden = !fromTemplate;
    el("newproject-template-details").hidden = !template;
    el("newproject-selected").textContent = template ? `${t("Selected template")} · ${template.full_name}` : "";
    existingMode.hidden = !fromTemplate;
    results.dataset.selected = String(Boolean(template));
    folderChoice(field, existingRoot);
    folderChoice(parentField, parent);
    const separator = parent?.includes("\\") ? "\\" : "/";
    path.hidden = !parent || !name.value.trim();
    path.textContent = clonedRoot || (path.hidden ? "" :
      `${parent}${parent.endsWith(separator) ? "" : separator}${name.value.trim()}`);
    for (const node of [close, cancel, field, prompt]) node.disabled = busy;
    for (const node of [existingMode, templateMode, publicToggle, query, publicQuery, parentField, name, statusAction]) node.disabled = fixed;
    find.disabled = fixed || searching;
    for (const row of [...results.querySelectorAll("button"), ...searchResults.querySelectorAll("button")]) {
      row.disabled = fixed;
      row.setAttribute("aria-pressed", String(row.dataset.template === template?.full_name));
    }
    go.disabled = busy || (fromTemplate
      ? !(template && parent && name.value.trim() && prompt.value.trim())
      : !existingRoot);
    go.textContent = t(progress || (fromTemplate ? "Create and start" : "Create"));
  };
  const renderList = (group, items, title) => {
    group.replaceChildren();
    group.hidden = !items.length;
    if (title && items.length) group.append(text("h3", "newproject-results-title", t(title)));
    for (const item of items) {
      const row = text("button", "newproject-result");
      row.type = "button";
      row.dataset.template = item.full_name;
      row.append(text("span", "newproject-result-name", item.full_name));
      if (item.private) row.append(text("span", "newproject-result-private", t("Private")));
      if (item.description) row.append(text("span", "newproject-result-description", item.description));
      row.addEventListener("click", () => {
        const suggested = template?.full_name.split("/").pop();
        if (!name.value.trim() || name.value === suggested) name.value = item.full_name.split("/").pop();
        template = item;
        error.hidden = true;
        draw();
        row.scrollIntoView?.({ block: "nearest" });
      });
      group.append(row);
    }
  };
  const renderAccount = () => {
    const term = query.value.trim().toLowerCase()
      .replace(/^https?:\/\/github\.com\//, "").replace(/\.git\/?$|\/$/, "");
    const matches = (item) => `${item.full_name} ${item.description || ""}`.toLowerCase().includes(term);
    const own = (account.owned || []).filter(matches);
    const shared = (account.shared || []).filter(matches);
    renderList(accountResults, own, "Owned by you");
    renderList(sharedResults, shared, "Shared with you");
    results.hidden = accountResults.hidden && sharedResults.hidden;
    let message = "";
    let action = "";
    if (account.status === "loading") message = t("Loading your GitHub templates…");
    if (account.status === "no_cli") {
      message = t("Install GitHub CLI to see your templates.");
      action = "Refresh templates";
    }
    if (account.status === "signed_out") {
      message = t("Sign in to see your GitHub templates.");
      action = signingIn ? "Refresh templates" : "Sign in to GitHub…";
    }
    if (account.status === "error") {
      message = t("Could not load templates from your GitHub account.");
      action = "Refresh templates";
    }
    if (account.status === "ready" && !own.length && !shared.length) {
      message = t(term ? "No templates found. Try another search." : "There are no templates in your GitHub account yet.");
    }
    if (account.status === "ready" && !term && !own.length && shared.length) {
      message = t("You don't own any templates yet.");
    }
    status.textContent = message;
    status.hidden = !message;
    status.title = account.error || "";
    statusAction.textContent = t(action);
    statusAction.hidden = !action;
    draw();
  };
  const renderPublic = () => {
    renderList(searchResults, publicTemplates || [], publicTerm ? "" : "Popular public templates");
    publicStatus.textContent = searching ? t("Searching GitHub…") : publicError
      || (publicTemplates?.length ? "" : t("No templates found. Try another search."));
    publicStatus.hidden = !publicStatus.textContent;
    draw();
  };
  const search = async () => {
    if (!publicOpen || !fromTemplate || searching || progress || clonedRoot) return;
    searching = true;
    publicTerm = publicQuery.value.trim();
    publicTemplates = [];
    publicError = "";
    renderPublic();
    try {
      publicTemplates = await invoke("github_templates", { query: publicTerm }) || [];
    } catch (reason) {
      publicError = String(reason);
    } finally {
      searching = false;
      if (!settled) renderPublic();
    }
  };
  const togglePublic = () => {
    publicOpen = !publicOpen;
    draw();
    if (!publicOpen) return;
    publicQuery.focus?.();
    if (publicTemplates === null) void search();
  };
  const loadAccount = async () => {
    signingIn = false;
    account = { status: "loading" };
    renderAccount();
    try {
      account = await invoke("github_account_templates", {}) || { status: "signed_out" };
    } catch (reason) {
      account = { status: "error", error: String(reason) };
    }
    if (!settled) renderAccount();
  };
  const accountAction = async () => {
    if (account.status !== "signed_out" || signingIn) return loadAccount();
    signingIn = true;
    renderAccount();
    try {
      await invoke("github_login", {});
    } catch (reason) {
      signingIn = false;
      if (!settled) {
        error.textContent = String(reason);
        error.hidden = false;
        renderAccount();
      }
    }
  };
  const chooseMode = (useTemplate) => {
    fromTemplate = useTemplate;
    error.hidden = true;
    draw();
    (fromTemplate ? query : field).focus?.();
  };

  draw();
  return new Promise((resolve) => {
    const finish = (value) => {
      if (settled) return;
      settled = true;
      for (const [node, event, handler] of listeners) node.removeEventListener?.(event, handler);
      if (dialog.open) dialog.close();
      resolve(value);
    };
    const showError = (reason) => {
      error.textContent = String(reason);
      error.hidden = false;
      error.scrollIntoView?.({ block: "nearest" });
    };
    const create = async () => {
      if (go.disabled) return;
      error.hidden = true;
      if (!fromTemplate) {
        progress = "Create";
        draw();
        if (await addProjectAt(existingRoot)) return finish(true);
        showError(el("notice").textContent);
        progress = "";
        draw();
        return;
      }
      const folderName = name.value.trim();
      if (!/^[a-z0-9_-][a-z0-9._-]{0,99}$/i.test(folderName) || folderName.endsWith(".")) {
        showError(t("Use letters, digits, dots, underscores or hyphens for the project folder name."));
        name.focus?.();
        return;
      }
      progress = clonedRoot ? "Starting conversation…" : "Cloning template…";
      draw();
      try {
        clonedRoot ||= await invoke("clone_project_template", {
          template: template.full_name, private: template.private, parent, name: folderName,
        });
        progress = "Starting conversation…";
        draw();
        thread ||= await invoke("new_thread", { root: clonedRoot, sandbox: "host" });
        await invoke("send", { thread, text: prompt.value.trim() });
      } catch (reason) {
        showError(reason);
        progress = "";
        draw();
        return;
      }
      remember("lastProject", clonedRoot);
      finish(true);
      await call("ensure_host", { thread });
      await select(thread);
    };
    const keys = (event) => {
      if (event.key !== "Enter" || event.isComposing) return;
      if (event.metaKey || event.ctrlKey) {
        event.preventDefault?.();
        void create();
      } else if (publicOpen && event.target === publicQuery) {
        event.preventDefault?.();
        void search();
      }
    };
    const chooseFolderFor = async (destination) => {
      try {
        const picked = await pickFolder();
        if (!picked || settled) return;
        if (destination) parent = picked;
        else existingRoot = picked;
        error.hidden = true;
        draw();
        (destination ? name : go).focus?.();
      } catch (reason) {
        if (!settled) showError(reason);
      }
    };
    const listeners = [
      [field, "click", () => chooseFolderFor(false)],
      [parentField, "click", () => chooseFolderFor(true)],
      [existingMode, "click", () => chooseMode(false)],
      [templateMode, "click", () => chooseMode(true)],
      [publicToggle, "click", togglePublic],
      [query, "input", renderAccount],
      [statusAction, "click", accountAction],
      [window, "focus", () => { if (signingIn) void loadAccount(); }],
      [find, "click", search],
      [name, "input", draw],
      [prompt, "input", draw],
      [close, "click", () => finish(false)],
      [cancel, "click", () => finish(false)],
      [go, "click", create],
      [dialog, "close", () => finish(false)],
      [dialog, "cancel", (event) => { if (progress) event.preventDefault(); }],
      [dialog, "keydown", keys],
    ];
    for (const [node, event, handler] of listeners) node.addEventListener(event, handler);
    dialog.showModal();
    query.focus?.();
    void loadAccount();
  });
}

// Where a conversation runs ---------------------------------------------------
// Chosen as the conversation is created, the way Orca asks where a new worktree lives. The
// sandbox of a project is made the first time a place that needs one is chosen.
const PLACES = [
  ["host", "This computer", "The agents run on this machine, as they always have."],
  ["runner", "This computer · runs in sandbox",
    "The agents run here, signed in as they are; tests, servers, Docker and Supabase run in a Linux sandbox of its own."],
  ["container", "Sandbox · container",
    "A Linux container of its own with a Docker daemon inside. The folder is mounted, not copied."],
  ["vm", "Sandbox · VM", "A virtual machine of its own: the strongest separation, slower to start."],
];

// Where a new thread runs -------------------------------------------------------
// Asked for every folder, since every place is offered: the ones the project has are ready,
// the others are made now. Leaving the project's own choice sends nothing, so the thread
// follows the project's setting later; the last choice per project is the next default.
const PLACE_ICONS = { host: "terminal", runner: "box", container: "box", vm: "box" };
const ALL_PLACES = PLACES.map(([key]) => key);

function lastPlaces() {
  const stored = remembered("spawn");
  return Array.isArray(stored) ? {} : stored || {};
}

/// The project is chosen from the known ones (a folder is added from the list's last item);
/// `root` is the one it was asked from, or null to take the current or last used.
function askSpawn(root, found, worktree, pinned = false) {
  const dialog = el("spawn");
  let where = found || { options: ALL_PLACES, ready: ["host"], mode: "host", docker: true };
  const ready = () => where.ready || where.options || ["host"];
  // A sandbox is made on the computer it is for; from here only one that is there is offered.
  const options = () => PLACES.filter(([key]) => (PEER ? ready() : where.options || ALL_PLACES).includes(key));
  const nameOf = () => state.projects.find((p) => p.root === root)?.name
    || (root ? root.split("/").filter(Boolean).pop() : "") || root;
  // A project whose folder is gone is passed over when the dialog picks one itself; one the
  // person named is kept, and says it cannot take a thread.
  const missing = (r) => state.projects.some((p) => p.root === r && p.missing);
  const gone = () => Boolean(root) && missing(root);
  if (root && missing(root) && !pinned) {
    root = null;
    found = null;
  }
  if (!root) {
    const last = remembered("lastProject");
    const usable = (r) => r && state.projects.some((p) => p.root === r && !p.missing);
    const current = openThread()?.project_root;
    root = [current, typeof last === "string" ? last : null].find(usable)
      || state.projects.find((p) => !p.missing)?.root || null;
  }
  const firstSandbox = () => state.setup.view?.sandbox?.ready === false;
  const later = () => t(firstSandbox()
    ? "The first time, the sandbox host is prepared too (several minutes)"
    : "Made the first time (several minutes)");
  const initial = () => {
    const last = lastPlaces()[root];
    const have = options().map(([key]) => key);
    const natural = have.includes(where.mode) ? where.mode : options()[0][0];
    return have.includes(last) ? last : natural;
  };
  let choice = initial();
  let docker = where.docker !== false;
  let useWorktree = worktree;
  let busy = false;
  let settled = false;
  let active = 0;
  const menu = el("spawn-menu");
  const trigger = el("spawn-place");
  const projectMenu = el("spawn-project-menu");
  const projectRow = el("spawn-project");
  const go = el("spawn-go");
  const needsDocker = () => !ready().includes(choice) && (choice === "container" || choice === "runner");

  el("spawn-title").textContent = t("New thread");
  el("spawn-project-label").textContent = t("Project");
  el("spawn-place-label").textContent = t("Runs on");
  el("spawn-close").replaceChildren(drawn("x"));
  el("spawn-cancel").textContent = t("Cancel");
  const mac = /Mac|iPhone|iPad/.test(window.navigator?.platform || "");
  el("spawn-kbd").textContent = mac ? "⌘ ↵" : "Ctrl ↵";
  el("spawn-error").hidden = true;
  el("spawn-worktree").hidden = !worktree;
  el("spawn-worktree").textContent = t("Create in a worktree");
  el("spawn-docker").textContent = t("Docker inside the sandbox");
  const row = (key, label) => {
    const node = text("span", "choice");
    node.append(drawn(PLACE_ICONS[key] || "box", "icon"), text("span", "name", t(label)));
    return node;
  };

  const closeMenu = () => {
    menu.hidden = true;
    trigger.setAttribute("aria-expanded", "false");
    projectMenu.hidden = true;
    projectRow.setAttribute("aria-expanded", "false");
  };
  const draw = () => {
    const shown = text("span", "choice");
    shown.append(drawn("folder", "icon"), text("span", "name", root ? nameOf() : t("Choose a project…")));
    projectRow.replaceChildren(shown, drawn("chevron-down", "fold"));
    projectRow.className = !root ? "select empty" : gone() ? "select gone" : "select";
    if (root) projectRow.setAttribute("title", root);
    projectMenu.replaceChildren();
    const entries = state.projects.map((p) => [p.root, p.name]);
    entries.forEach(([key, name], index) => {
      const option = text("button", "option");
      option.type = "button";
      option.dataset.key = key;
      option.setAttribute("role", "option");
      option.setAttribute("aria-selected", String(key === root));
      option.dataset.active = String(index === active && !projectMenu.hidden);
      const gone = state.projects.find((p) => p.root === key)?.missing;
      const label = text("span", "choice");
      label.append(drawn("folder", "icon"), text("span", "name", name));
      option.append(label);
      if (key && key !== name) option.setAttribute("title", key);
      if (gone) {
        option.setAttribute("aria-disabled", "true");
        option.classList.add("missing");
        option.append(text("span", "later gone", t("Folder not found")));
      } else {
        option.addEventListener("click", () => takeProject(key));
      }
      projectMenu.append(option);
    });
    const [, label, about] = PLACES.find(([key]) => key === choice);
    trigger.replaceChildren(row(choice, label), drawn("chevron-down", "fold"));
    trigger.setAttribute("title", t(label));
    el("spawn-about").replaceChildren(text("span", null, t(about)));
    if (!ready().includes(choice)) el("spawn-about").append(text("span", "later", later()));
    el("spawn-worktree").setAttribute("aria-checked", String(useWorktree));
    el("spawn-docker").hidden = !needsDocker();
    el("spawn-docker").setAttribute("aria-checked", String(docker));
    menu.replaceChildren();
    options().forEach(([key, name, description], index) => {
      const option = text("button", "option");
      option.type = "button";
      option.dataset.key = key;
      option.setAttribute("role", "option");
      option.setAttribute("aria-selected", String(key === choice));
      option.dataset.active = String(index === active);
      option.dataset.ready = String(ready().includes(key));
      option.append(row(key, name), text("span", "where", t(description)));
      if (!ready().includes(key)) option.append(text("span", "later", later()));
      option.addEventListener("click", () => {
        choice = key;
        closeMenu();
        draw();
        trigger.focus?.();
      });
      menu.append(option);
    });
    const none = !state.projects.length;
    for (const node of [trigger, el("spawn-worktree"), el("spawn-docker")]) node.disabled = busy;
    projectRow.disabled = busy || none;
    if (none) el("spawn-about").replaceChildren(text("span", null, t("No projects yet. Add one with + on the left.")));
    go.disabled = busy || !root || gone();
    if (gone()) el("spawn-about").replaceChildren(text("span", "later gone", t("The folder was not found. A new thread cannot be made in this project.")));
    if (!busy) el("spawn-go-label").textContent = t("Create");
  };
  // Two lists, one open at a time; the keys act on whichever is.
  const lists = () => [
    { node: menu, trigger, count: () => options().length, skip: () => false, pick: (i) => { choice = options()[i][0]; } },
    { node: projectMenu, trigger: projectRow, count: () => state.projects.length, skip: (i) => Boolean(state.projects[i]?.missing), pick: (i) => takeProject(state.projects[i].root) },
  ];
  const openList = () => lists().find((l) => !l.node.hidden);
  const openMenu = (which = menu) => {
    closeMenu();
    active = which === menu ? Math.max(0, options().findIndex(([key]) => key === choice))
      : Math.max(0, state.projects.findIndex((p) => p.root === root && !p.missing));
    which.hidden = false;
    (which === menu ? trigger : projectRow).setAttribute("aria-expanded", "true");
    draw();
    which.querySelectorAll(".option")[active]?.focus?.();
  };
  const move = (by) => {
    const list = openList();
    // Past what cannot be chosen.
    for (let n = 0; n < list.count(); n += 1) {
      active = (active + by + list.count()) % list.count();
      if (!list.skip(active)) break;
    }
    draw();
    list.node.querySelectorAll(".option")[active]?.focus?.();
  };
  /// A project chosen from the list.
  const takeProject = async (key) => {
    closeMenu();
    const next = key;
    if (next === root && where) return draw();
    const now = await call("placement", { root: next });
    if (settled) return;
    root = next;
    if (now?.options?.length) where = now;
    choice = initial();
    docker = where.docker !== false;
    el("spawn-error").hidden = true;
    draw();
    projectRow.focus?.();
  };
  draw();

  return new Promise((resolve) => {
    let removeClicks = () => {};
    const finish = (value) => {
      if (settled) return;
      settled = true;
      removeClicks();
      dialog.removeEventListener("close", closed);
      dialog.removeEventListener("keydown", keys);
      dialog.removeEventListener("cancel", cancel);
      if (dialog.open) dialog.close();
      resolve(value);
    };
    const closed = () => finish(false);
    const cancel = (event) => {
      // Esc closes the list before it closes the dialog.
      if (openList()) {
        event.preventDefault?.();
        closeMenu();
        trigger.focus?.();
      }
    };
    const create = async () => {
      if (busy || !root || gone()) return;
      busy = true;
      el("spawn-error").hidden = true;
      const making = !ready().includes(choice);
      const steps = [
        ...(making ? [{ label: firstSandbox() ? "Setting up the sandbox host and the sandbox" : "Creating the sandbox", state: "pending" }] : []),
        { label: useWorktree ? "Creating the worktree" : "Opening the conversation", state: "pending" },
      ];
      const step = (index) => {
        if (steps[index - 1]) Object.assign(steps[index - 1], { state: "done", to: Date.now() });
        if (steps[index]) Object.assign(steps[index], { state: "running", from: Date.now() });
        el("spawn-steps").replaceChildren(...stepRows(steps));
      };
      el("spawn-steps").hidden = !making && !useWorktree;
      step(0);
      draw();
      if (making) {
        // The first sandbox also sets up the host: Lima, the VM and the image come down now.
        el("spawn-go-label").textContent = t(firstSandbox()
          ? "Setting up the sandbox host, then the sandbox (several minutes the first time)…"
          : "Creating the sandbox…");
      }
      // Only a choice other than the project's own is sent: the thread follows the project
      // setting otherwise.
      const sandbox = making || choice !== where.mode ? choice : null;
      const args = { root };
      if (useWorktree) args.worktree = true;
      if (sandbox) args.sandbox = sandbox;
      try {
        if (making) {
          await invoke("place", { root, mode: choice, docker: docker && (choice === "container" || choice === "runner") });
          step(1);
        }
        const id = await invoke("new_thread", args);
        step(steps.length);
        el("spawn-steps").hidden = true;
        openedWith.set(id, steps.filter((s) => s.label !== "Opening the conversation"));
        capped(openedWith, 50);
        await adoptIssue(id);
        const stored = lastPlaces();
        stored[root] = choice;
        remember("spawn", stored);
        remember("lastProject", root);
        finish(true);
        if (id) {
          state.thread = id;
          await refresh(true);
        }
      } catch (error) {
        el("spawn-steps").hidden = true;
        el("spawn-error").textContent = String(error);
        el("spawn-error").hidden = false;
        busy = false;
        draw();
      }
    };
    const keys = (event) => {
      const list = openList();
      if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
        event.preventDefault?.();
        create();
      } else if (list && event.key === "Escape") {
        event.preventDefault?.();
        event.stopPropagation?.();
        closeMenu();
        list.trigger.focus?.();
      } else if (list && event.key === "ArrowDown") {
        event.preventDefault?.();
        move(1);
      } else if (list && event.key === "ArrowUp") {
        event.preventDefault?.();
        move(-1);
      } else if (list && event.key === "Home") {
        event.preventDefault?.();
        active = -1;
        move(1);
      } else if (list && event.key === "End") {
        event.preventDefault?.();
        active = list.count();
        move(-1);
      } else if (list && event.key === "Enter") {
        event.preventDefault?.();
        const at = active;
        closeMenu();
        list.pick(at);
        draw();
        list.trigger.focus?.();
      } else if (!list && (event.key === "ArrowDown" || event.key === "ArrowUp")
        && (event.target === trigger || event.target === projectRow)) {
        event.preventDefault?.();
        openMenu(event.target === trigger ? menu : projectMenu);
      }
    };
    const clicks = [
      [trigger, () => (menu.hidden ? openMenu(menu) : closeMenu())],
      [projectRow, () => (projectRow.disabled ? null : projectMenu.hidden ? openMenu(projectMenu) : closeMenu())],
      [el("spawn-worktree"), () => {
        useWorktree = !useWorktree;
        draw();
      }],
      [el("spawn-docker"), () => {
        docker = !docker;
        draw();
      }],
      [el("spawn-close"), () => finish(false)],
      [el("spawn-cancel"), () => finish(false)],
      [go, create],
    ];
    for (const [node, handler] of clicks) node.addEventListener("click", handler);
    removeClicks = () => {
      for (const [node, handler] of clicks) node.removeEventListener("click", handler);
    };
    dialog.addEventListener("close", closed);
    dialog.addEventListener("keydown", keys);
    dialog.addEventListener("cancel", cancel);
    dialog.showModal();
    (root ? trigger : projectRow).focus?.();
    // Opened from a project without its placement in hand: read it now.
    if (!found && root && !gone()) {
      call("placement", { root }).then((now) => {
        if (settled || !now?.options?.length) return;
        where = now;
        choice = initial();
        docker = where.docker !== false;
        draw();
      });
    }
  });
}

// Setup ------------------------------------------------------------------------------
// What the window asks first: whether anything here can be routed to. Orochi drives the CLIs
// on this computer, and a window opened from Finder used to find none of them; so the window
// reads `orochi setup --check` when it opens and, where nothing is usable, offers to put in
// what is missing. Installing is `orochi setup` run in the background (`sandbox_job`, as the
// Sandboxes screen runs its operations), and the dialog follows its log; a sign-in opens
// Terminal, since every CLI's sign-in takes a browser and a keyboard.

/// Once per window: read what is here, and open the dialog if nothing can be used.
async function checkSetup() {
  if (state.setup.asked) return;
  state.setup.asked = true;
  const view = await call("setup_status", {});
  if (!view) return;
  state.setup.view = view;
  state.setup.at = Date.now();
  if (!view.ready || (view.decision && !view.decision.backend)) await openSetup();
}

/// The dialog's pages, in order: what is installed, the sandbox, the decision model.
const SETUP_PAGES = [
  ["agents", "Agents"],
  ["sandbox", "Sandbox"],
  ["decision", "Decision model"],
];

async function openSetup() {
  state.setup.open = true;
  // It opens where something is asked of you: nothing usable yet, then a decision model.
  const view = state.setup.view;
  state.setup.page = view && view.ready && view.decision && !view.decision.backend ? "decision" : "agents";
  el("setup-title").textContent = t("Set up Orochi");
  el("setup-close").replaceChildren(drawn("x"));
  el("setup-later").textContent = t("Later");
  el("setup").showModal();
  await drawSetup(true);
}

function closeSetup() {
  state.setup.open = false;
  el("setup").close();
}

el("setup-close").addEventListener("click", closeSetup);
el("setup-later").addEventListener("click", closeSetup);
el("setup").addEventListener("close", () => {
  state.setup.open = false;
});

const INSTALLED = new Set(["ready", "adapter_required"]);

function setupRow(name, note, done, action) {
  const row = text("div", "setup-row");
  row.dataset.name = name;
  row.append(text("span", `mark ${done ? "ok" : "todo"}`), text("span", "name", name), text("span", "note", note));
  row.append(action || text("span"));
  return row;
}

async function drawSetup(fresh) {
  if (fresh) {
    const view = await call("setup_status", {});
    if (view) state.setup.view = view;
  }
  state.setup.at = Date.now();
  const view = state.setup.view;
  if (!view) return;
  const body = el("setup-body");
  body.replaceChildren();
  const running = view.jobs.some((j) => j.exit === null || j.exit === undefined);
  const last = view.jobs[0];
  // The run's steps, as `orochi setup` reports them: decided before the first one starts, so
  // what is still to come is listed from the beginning, each marked as it goes and timed.
  const progress = view.progress && last && view.progress.job === last.id ? view.progress : null;
  const failed = Boolean(last) && !running && last.exit !== 0;
  // While a run is under way, or when one failed, the steps are the whole dialog, as an
  // installer's are; what is installed and signed in is shown once it has finished.
  const live = Boolean(progress) && (running || failed);
  const page = state.setup.page || "agents";

  // Which page this is, and what each has come to; any of them can be gone to directly.
  const nav = text("nav", "setup-pages");
  const done = {
    agents: view.ready,
    sandbox: Boolean(view.sandbox?.ready),
    decision: Boolean(view.decision?.backend),
  };
  SETUP_PAGES.forEach(([key, label], i) => {
    const tab = document.createElement("button");
    tab.type = "button";
    tab.dataset.page = key;
    if (key === page) tab.setAttribute("aria-current", "step");
    const mark = text("span", "mark");
    if (done[key]) mark.append(drawn("check", "icon"));
    else mark.textContent = String(i + 1);
    tab.append(mark, text("span", "name", t(label)));
    tab.addEventListener("click", () => {
      state.setup.page = key;
      drawSetup(false);
    });
    nav.append(tab);
  });
  body.append(nav);

  if (!live && page === "agents") {
    body.append(text("p", "where", t(view.ready
      ? "At least one agent is ready. Anything else can be added here later."
      : "Orochi drives the coding CLIs installed and signed in on this computer. Nothing here can be used yet: choose what to install, then sign in.")));
  }
  if (!live && page === "sandbox") {
    body.append(text("p", "where", t("A project's tests, servers and Docker can run in a Linux sandbox of its own instead of on this computer.")));
  }

  const rows = text("div", "setup-rows");
  const sandboxRows = text("div", "setup-rows");
  rows.append(setupRow(
    t("Node.js"),
    view.node.ok
      ? `${view.node.version || ""}${view.node.managed ? ` · ${t("installed by Orochi")}` : ""}`
      : t(view.node.path ? "too old; Node.js 22 or later will be installed" : "will be installed under Orochi's data directory"),
    view.node.ok,
  ));
  if (view.gh) {
    rows.append(setupRow(
      t("GitHub CLI"),
      view.gh.ok
        ? `${view.gh.version || ""}${view.gh.managed ? ` · ${t("installed by Orochi")}` : ""}`
        : t("will be installed; it opens pull requests from helpers' worktrees"),
      view.gh.ok,
    ));
  }
  for (const agent of view.agents) {
    const installed = INSTALLED.has(agent.status);
    let note;
    let action = null;
    let done = false;
    if (!installed && agent.installable) {
      note = t("not installed");
      const label = document.createElement("label");
      const box = document.createElement("input");
      box.type = "checkbox";
      box.checked = state.setup.chosen.has(agent.id);
      box.disabled = running;
      box.addEventListener("change", () => {
        if (box.checked) state.setup.chosen.add(agent.id);
        else state.setup.chosen.delete(agent.id);
        drawSetup(false);
      });
      label.append(box, text("span", null, t("Install")));
      action = label;
    } else if (!installed) {
      note = t("not installed");
      if (agent.docs) {
        const link = document.createElement("a");
        link.href = agent.docs;
        link.textContent = t("How to install");
        // In the browser, not in this window: a page the webview navigated to would be the
        // whole app until it was closed.
        link.addEventListener("click", (event) => {
          event.preventDefault();
          call("open_docs", { url: agent.docs });
        });
        action = link;
      }
    } else if (agent.signed_in === false || loginNames.includes(agent.id)) {
      note = t("installed · not signed in");
      const button = document.createElement("button");
      button.type = "button";
      button.textContent = t("Sign in…");
      button.title = t("Sign-in opens in Terminal: the CLI opens a browser and takes the result at the keyboard.");
      button.addEventListener("click", () => startLogin(agent.id));
      action = button;
    } else {
      note = t(agent.signed_in ? "installed · signed in" : "installed");
      done = true;
      if (agent.login || agent.signed_in == null) {
        const button = text("button", null, t(agent.signed_in ? "Sign in again…" : "Sign in…"));
        button.type = "button";
        button.addEventListener("click", () => startLogin(agent.id));
        action = button;
      }
    }
    rows.append(setupRow(agent.id, note, done, action));
  }
  const toSignIn = view.agents.filter((agent) => INSTALLED.has(agent.status) &&
    (loginNames.includes(agent.id) || (agent.signed_in !== true && agent.login))).map((agent) => agent.id);
  if (toSignIn.length > 1) {
    const button = text("button", null, t("Sign in together…"));
    button.type = "button";
    button.addEventListener("click", () => startLogin(toSignIn.join(" ")));
    rows.append(setupRow(t("Agent accounts"), toSignIn.join(", "), false, button));
  }
  // The sandbox host is offered beside the agents: a project's tests, servers and Docker run
  // in it. Unticked: it is set up the first time a project is given one, since most never are.
  const sandbox = view.sandbox;
  if (sandbox) {
    if (state.setup.sandbox === null) state.setup.sandbox = false;
    let action = null;
    if (!sandbox.ready && sandbox.supported) {
      const label = document.createElement("label");
      const box = document.createElement("input");
      box.type = "checkbox";
      box.checked = state.setup.sandbox;
      box.disabled = running;
      box.addEventListener("change", () => {
        state.setup.sandbox = box.checked;
        drawSetup(false);
      });
      label.append(box, text("span", null, t("Set up")));
      action = label;
    }
    sandboxRows.append(setupRow(
      t("Sandbox"),
      t(sandbox.vm ? (sandbox.vm === "Running" ? "VM running" : "VM stopped")
        : sandbox.supported ? "not set up · comes down when a project first runs in one (Lima, a Linux VM, Incus and the image, a few hundred MB); tick to have it now"
          : "not available on this machine"),
      sandbox.ready,
      action,
    ));
  }
  if (!live && page === "agents") body.append(rows);
  if (!live && page === "sandbox") body.append(sandboxRows);
  state.setup.decision.apply = null;
  if (page === "decision" && view.decision) body.append(decisionSection(view));
  const installing = page !== "decision";

  if (installing && last && progress && (live || state.setup.details)) {
    const cancelled = !running && last.exit === 130;
    const steps = progress.steps;
    const finished = steps.filter((s) => s.state === "done" || s.state === "skipped").length;
    const current = steps.find((s) => s.state === "running") || steps.find((s) => s.state === "failed");
    const section = text("section", "setup-progress");
    const head = text("div", "setup-head");
    head.append(text("span", "current", running
      ? stepName(current?.name || "")
      : t(cancelled ? "Setup was cancelled." : failed ? "Setup failed. Fix what it says below and try again." : "Setup finished.")));
    head.append(text("span", "count", `${Math.min(finished + (running ? 1 : 0), steps.length)} ${t("of")} ${steps.length} ${t("steps")}`));
    section.append(head);
    const bar = text("div", `setup-bar${failed ? " failed" : ""}`);
    const fill = text("i");
    fill.style.width = `${Math.round((finished / Math.max(1, steps.length)) * 100)}%`;
    bar.append(fill);
    section.append(bar);
    const list = text("div", "setup-steps");
    for (const step of steps) {
      // A run stopped from here leaves its step written as under way; it is not.
      const shown = cancelled && step.state === "running" ? "failed" : step.state;
      const row = text("div", `setup-step ${shown}`);
      row.dataset.state = shown;
      const mark = text("span", "mark");
      if (shown === "done") mark.append(drawn("check", "icon"));
      if (shown === "failed") mark.append(drawn("x", "icon"));
      row.append(mark, text("span", "name", stepName(step.name)));
      row.append(text("span", "took", step.started_at && step.finished_at ? `${((step.finished_at - step.started_at) / 1000).toFixed(1)}s` : ""));
      // What a step came to is for the log, except why one failed, which is the point.
      if (step.detail && (shown === "failed" || state.setup.details)) {
        row.append(text("span", "detail", step.detail));
      }
      list.append(row);
    }
    section.append(list);
    body.append(section);
  } else if (installing && last && (running || failed || !state.setup.details)) {
    body.append(text("p", "where", t(running
      ? "Installing. Node.js and the CLIs chosen go under Orochi's data directory; nothing on the system is changed."
      : last.exit === 0 ? "Setup finished." : last.exit === 130 ? "Setup was cancelled." : "Setup failed. Fix what it says below and try again.")));
  }
  if (installing && last && state.setup.details) {
    const log = text("pre", null, last.tail);
    log.id = "setup-log";
    if (!running && last.exit !== 0) log.className = "failed";
    body.append(log);
  }
  el("setup-details").hidden = !last || !installing;
  el("setup-details").textContent = t(state.setup.details ? "Hide details" : "Show details");
  el("setup-details").setAttribute("aria-expanded", String(state.setup.details));
  el("setup-cancel").hidden = !running || !installing;
  el("setup-cancel").textContent = t("Cancel");
  el("setup-cancel").dataset.job = running ? view.jobs.find((j) => j.exit === null || j.exit === undefined).id : "";

  const index = SETUP_PAGES.findIndex(([key]) => key === page);
  const back = el("setup-back");
  back.hidden = index <= 0;
  back.textContent = t("Back");
  // Install where something is ticked; otherwise on to the next page, and Done on the last.
  const go = el("setup-go");
  const choosing = page === "decision" && Boolean(state.setup.decision.apply);
  go.dataset.action = choosing ? "use"
    : page === "decision" ? "done" : running ? "wait" : somethingToInstall() ? "install" : "next";
  go.textContent = t({ use: "Use this", done: "Done", wait: "Installing…", install: "Install", next: "Next" }[go.dataset.action]);
  go.disabled = go.dataset.action === "wait" || (choosing && !state.setup.decision.ready);
}

// The decision model reads each request before routing. Choosing one is part of setup: a
// local one downloads there and then (`orochi decision use local`, run as a job, its bytes in
// `decision/download.json`), a cloud one takes the key there and then.
function decisionJobRunning(view) {
  return (view.decision_jobs || []).find((j) => j.exit === null || j.exit === undefined) || null;
}

function decisionSize(bytes) {
  return bytes >= 1e9 ? `${(bytes / 1e9).toFixed(1)} GB` : `${Math.round((bytes || 0) / 1e6)} MB`;
}

/// Why the recommendation is what it is, said here from the numbers the core measured.
function decisionReason(rec, d) {
  const main = d.models.find((m) => m.name === rec.model);
  if (rec.fits) {
    return t("This machine has {memory} GB of memory and room for the {size} download.")
      .replace("{memory}", rec.memory_gb).replace("{size}", decisionSize(main?.bytes));
  }
  return t(rec.local_supported
    ? "This machine is short of memory or disk for the recommended model."
    : "llama.cpp has no build for this machine.");
}

/// The models offered where it runs. Only this machine has a recommended one, listed first; in
/// the cloud which provider sees the request is the user's to choose, so nothing is.
function decisionModels(d, place) {
  if (place !== "local") return d.models.filter((m) => Boolean(m.cloud));
  const list = d.models.filter((m) => m.local);
  return [...list.filter((m) => m.name === d.recommendation.model), ...list.filter((m) => m.name !== d.recommendation.model)];
}

/// The decision model's choice, drawn in the setup dialog and on its own settings page; `redraw`
/// is how the one it is in draws itself again (`fresh` re-reads what the core says).
/// In the setup dialog (`inDialog`) the choice is applied by the dialog's own button, so the
/// section draws none: one button at the foot, never two that look alike. `ds.apply` is what
/// that button does, and `ds.ready` whether it can yet (a cloud model waits for its key).
function decisionSection(view, redraw = (fresh) => drawSetup(fresh), inDialog = true) {
  const d = view.decision;
  const ds = state.setup.decision;
  ds.apply = null;
  ds.ready = false;
  const section = text("section", "decision");
  section.append(text("h3", null, t("Decision model")));
  const job = decisionJobRunning(view);
  const lastJob = (view.decision_jobs || [])[0];
  if (job) {
    const dl = view.decision_download;
    const mine = dl && dl.job === job.id && dl.state === "running";
    section.append(text("p", "where", mine
      ? `${t("Downloading {file}").replace("{file}", dl.file)} · ${(dl.done / 1e9).toFixed(2)} / ${(dl.total / 1e9).toFixed(2)} GB`
      : t("Starting the decision model and asking it one question…")));
    const bar = text("div", "setup-bar");
    const fill = text("i");
    fill.style.width = mine && dl.total ? `${Math.round((dl.done / dl.total) * 100)}%` : "100%";
    if (!mine) bar.classList.add("busy");
    bar.append(fill);
    section.append(bar);
    return section;
  }
  if (d.backend && !ds.changing) {
    const model = d.models.find((m) => m.name === d.model);
    const provider = model?.cloud && d.providers.find((p) => p.name === model.cloud.provider);
    const where = d.backend === "local" ? t("on this machine")
      : d.backend === "cloud" ? t("on {provider}").replace("{provider}", provider?.label || t("the cloud")) : null;
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = t("Change…");
    button.addEventListener("click", () => { ds.changing = true; redraw(false); });
    section.append(setupRow(t("Decision model"), where ? `${d.model} · ${where}` : t("off · keyword profile only"), d.backend !== "off", button));
    return section;
  }
  section.append(text("p", "where", t("Orochi reads each request with a decision model to choose who does it: what kind of work it is and how hard.")));
  if (lastJob && lastJob.exit !== 0 && lastJob.exit !== null && lastJob.exit !== undefined) {
    const lines = (lastJob.tail || "").trim().split("\n");
    section.append(text("p", "where failed", `${t("That did not work. Choose again, or go without one.")} ${lines[lines.length - 1] || ""}`));
  }
  const rec = d.recommendation;
  if (!ds.place) ds.place = rec.backend || "cloud";

  // Where it runs.
  const places = text("div", "decision-places");
  const offered = [
    ["local", t("On this machine"), t("Downloaded now; requests never leave this machine.")],
    ["cloud", t("In the cloud"), t("Each request's text is sent to the provider, with its API key.")],
    ["off", t("None"), t("Route by keywords alone.")],
  ].filter(([place]) => place !== "local" || rec.local_supported);
  for (const [place, name, note] of offered) {
    const label = document.createElement("label");
    label.className = "decision-place";
    label.dataset.place = place;
    const radio = document.createElement("input");
    radio.type = "radio";
    radio.name = "decision-place";
    radio.checked = ds.place === place;
    radio.addEventListener("change", () => { ds.place = place; redraw(false); });
    const words = text("span", "words");
    const title = text("span", "name");
    title.append(text("span", null, name));
    if (place === rec.backend) title.append(text("span", "badge", t("Recommended")));
    words.append(title, text("span", "note", note));
    label.append(radio, words);
    places.append(label);
  }
  section.append(places);
  if (ds.place === "local" && rec.local_supported) section.append(text("p", "where", decisionReason(rec, d)));

  // Which model there.
  let chosen = null;
  if (ds.place !== "off") {
    const models = decisionModels(d, ds.place);
    if (!ds.model || !models.some((m) => m.name === ds.model[ds.place])) {
      ds.model = { ...(ds.model || {}), [ds.place]: ds.model?.[ds.place] && models.some((m) => m.name === ds.model[ds.place]) ? ds.model[ds.place] : models[0]?.name };
    }
    const list = text("div", "decision-choices");
    for (const m of models) {
      const label = document.createElement("label");
      label.className = "decision-choice";
      label.dataset.model = m.name;
      const radio = document.createElement("input");
      radio.type = "radio";
      radio.name = "decision-model";
      radio.checked = ds.model[ds.place] === m.name;
      radio.addEventListener("change", () => { ds.model[ds.place] = m.name; redraw(false); });
      const words = text("span", "words");
      const title = text("span", "name");
      title.append(text("span", null, m.name));
      if (ds.place === "local" && rec.backend === "local" && m.name === rec.model) {
        title.append(text("span", "badge", t("Recommended")));
      }
      words.append(title);
      const provider = m.cloud && d.providers.find((p) => p.name === m.cloud.provider);
      const facts = ds.place === "local"
        ? [decisionSize(m.bytes), m.license]
        : [provider?.label || m.cloud.provider, m.license];
      words.append(text("span", "note", `${t(m.summary)} · ${facts.join(" · ")}`));
      words.append(text("span", "note measured", m.measured
        ? t("Measured here: kind of work right {right} of {of}").replace("{right}", m.measured.right).replace("{of}", m.measured.of)
        : t("Not measured here")));
      label.append(radio, words);
      list.append(label);
    }
    section.append(list);
    chosen = models.find((m) => m.name === ds.model[ds.place]);
  }

  // A cloud model takes its own provider's key.
  const provider = ds.place === "cloud" && chosen?.cloud ? d.providers.find((p) => p.name === chosen.cloud.provider) : null;
  const needsKey = Boolean(provider) && !d.keys?.[provider.name];
  const use = document.createElement("button");
  use.type = "button";
  use.textContent = t("Use this");
  if (needsKey) {
    const keyRow = text("div", "decision-key-row");
    const input = document.createElement("input");
    input.type = "password";
    input.autocomplete = "off";
    input.placeholder = t("{provider} API key").replace("{provider}", provider.label);
    input.value = ds.key[provider.name] || "";
    input.className = "decision-key";
    input.dataset.provider = provider.name;
    input.addEventListener("input", () => {
      ds.key[provider.name] = input.value;
      use.disabled = !input.value.trim();
      ds.ready = !use.disabled;
      if (inDialog) el("setup-go").disabled = !ds.ready;
    });
    const link = document.createElement("a");
    link.href = provider.key_url;
    link.textContent = t("Get a key");
    link.addEventListener("click", (event) => { event.preventDefault(); call("open_docs", { url: provider.key_url }); });
    keyRow.append(input, link);
    section.append(keyRow);
  }
  use.disabled = needsKey && !(ds.key[provider.name] || "").trim();
  const apply = async () => {
    use.disabled = true;
    if (needsKey) {
      await call("decision_key", { provider: provider.name, key: ds.key[provider.name].trim() });
      ds.key[provider.name] = "";
    }
    ds.changing = false;
    await call("sandbox_job", { request: { op: "decision", backend: ds.place, model: chosen?.name || d.model } });
    await redraw(true);
  };
  ds.apply = apply;
  ds.ready = !use.disabled;
  if (!inDialog) {
    use.addEventListener("click", apply);
    const foot = text("div", "decision-foot");
    foot.append(use);
    section.append(foot);
  }
  return section;
}

/// A step's name in the window's language. The agent's name inside it stays as it is.
function stepName(name) {
  const agent = name.match(/^(Installing|Preparing the ACP adapter for) (\S+)$/);
  if (agent) {
    return t(agent[1] === "Installing" ? "Installing {agent}" : "Preparing the ACP adapter for {agent}")
      .replace("{agent}", agent[2]);
  }
  return t(name);
}

el("setup-details").addEventListener("click", () => {
  state.setup.details = !state.setup.details;
  drawSetup(false);
});

el("setup-cancel").addEventListener("click", async () => {
  const id = el("setup-cancel").dataset.job;
  if (!id) return;
  await call("cancel_job", { id });
  await drawSetup(true);
});

/// Whether anything is ticked to be put in: an agent's CLI, or the sandbox host.
function somethingToInstall() {
  const view = state.setup.view;
  const sandbox = Boolean(state.setup.sandbox) && !view?.sandbox?.ready;
  return state.setup.chosen.size > 0 || sandbox;
}

function setupPage(step) {
  const index = SETUP_PAGES.findIndex(([key]) => key === state.setup.page);
  const next = SETUP_PAGES[Math.min(SETUP_PAGES.length - 1, Math.max(0, index + step))];
  state.setup.page = next[0];
  drawSetup(false);
}

el("setup-back").addEventListener("click", () => setupPage(-1));

el("setup-go").addEventListener("click", async () => {
  const action = el("setup-go").dataset.action;
  if (action === "done") {
    closeSetup();
    return;
  }
  if (action === "use") {
    await state.setup.decision.apply?.();
    return;
  }
  if (action === "next") {
    setupPage(1);
    return;
  }
  if (action !== "install") return;
  const install = [...state.setup.chosen];
  const sandbox = Boolean(state.setup.sandbox) && !state.setup.view?.sandbox?.ready;
  state.setup.chosen.clear();
  await call("sandbox_job", { request: { op: "prepare", install, sandbox } });
  await drawSetup(true);
});

// Sandboxes ------------------------------------------------------------------------
// Everything `orochi sandbox` does, from the window. An operation is the same command run in
// the background (`sandbox_job`), and this screen follows its output, so a long image build
// neither freezes the window nor has a second implementation here.

/// The side pane follows just the selected sandbox, independently of conversation updates.
let sideSandbox = null;
function showSandbox(where, root) {
  const panel = el("side-sandbox");
  if (!where?.name || where.mode === "host") {
    if (!sideSandbox && panel.hidden) return;
    sideSandbox = null;
    panel.hidden = true;
    panel.open = false;
    panel.replaceChildren();
    return;
  }
  const key = JSON.stringify([root, where.name, where.mode, where.tier, where.docker]);
  if (sideSandbox?.key === key) return;
  panel.open = false;
  panel.hidden = false;
  const summary = text("summary");
  const name = text("strong", null, where.name);
  name.title = where.name;
  const status = text("span", "sandbox-health", t(PEER ? "Remote" : "Checking"));
  status.setAttribute("role", "status");
  summary.append(text("span", null, t("Sandbox")), name, status);
  const facts = text("dl");
  const actions = text("div", "sandbox-tools");
  const refresh = sandboxAction("Refresh", () => readSandbox());
  const stamp = text("span");
  if (!PEER) actions.append(stamp, refresh, sandboxAction("Sandbox settings", () => openPanel("sandboxes")));
  panel.replaceChildren(summary, facts, actions);
  sideSandbox = { key, where, facts, status, refresh, stamp, next: 0 };
  panel.ontoggle = () => {
    if (panel.open && sideSandbox && performance.now() - sideSandbox.last > 5000) void readSandbox();
  };
  drawSandboxFacts(sideSandbox);
  void readSandbox();
}

function drawSandboxFacts({ where, facts }, view, project) {
  const rows = [];
  const add = (label, value) => rows.push(text("dt", null, t(label)), text("dd", null, value));
  const tier = (project?.tier || where.tier || where.mode) === "vm" ? "VM" : t("Container");
  add("Environment", tier);
  if (where.mode === "runner") add("Agents", t("This computer"));
  if (view?.client === "lima") add("Host VM", t(view.vm?.toLowerCase() || "not created"));
  if (view?.client === "incus") add("Host", t(view.local ? "Local Incus host" : "Incus host elsewhere"));
  add("Docker", t((project?.docker ?? where.docker) ? "Enabled" : "Disabled"));
  if (project?.status === "running" && view.reachable) {
    if (project.address) add("IP address", project.address);
    if (project.focused?.length) add("Forwarded ports", project.focused.map(port => "localhost:" + port).join(", "));
    if (project.url) add("Gateway", project.url);
  }
  facts.replaceChildren(...rows);
}

async function readSandbox() {
  const current = sideSandbox;
  if (!current || PEER || current.refresh.disabled) return;
  current.refresh.disabled = true;
  let view;
  try {
    view = await invoke("sandboxes", { project: current.where.name });
  } catch {
    // A failed read must not leave a green indicator or an old address behind.
  }
  if (sideSandbox !== current) return;
  const project = view?.projects?.find(p => p.name === current.where.name);
  const stopped = view?.client === "lima" && view.vm === "Stopped";
  const status = stopped ? "stopped" : !view?.reachable ? "unreachable" : project?.status || "missing";
  current.status.dataset.state = status;
  setText(current.status, t(status) + (project?.busy ? " · " + t("working…") : ""));
  drawSandboxFacts(current, view, project);
  current.refresh.disabled = false;
  current.last = performance.now();
  current.next = current.last + (project?.busy ? 5000 : 30000);
  current.stamp.textContent = new Date().toLocaleTimeString();
  current.stamp.title = t("Last checked");
}

/// Says in the thread's header where its agents run, and opens the screen that changes it.
async function drawPlace(root) {
  const head = el("thread-where");
  const selected = state.thread;
  const workspace = state.workspace;
  let where = null;
  if (root) {
    try {
      where = await invoke("placement", { root });
    } catch {
      where = null;
    }
  }
  if (selected !== state.thread || workspace !== state.workspace) return;
  showSandbox(where, root);
  if (!where?.name || where.mode === "host") return;
  const pill = document.createElement(PEER ? "span" : "button");
  if (!PEER) pill.type = "button";
  pill.className = "place-pill";
  const label = { vm: "Sandbox · VM", runner: "This computer · runs in sandbox" }[where.mode] || "Sandbox · container";
  pill.textContent = `${t(label)} · ${where.name}`;
  if (!PEER) pill.addEventListener("click", () => openPanel("sandboxes"));
  head.append(" ", pill);
}

async function job(request) {
  try {
    await invoke("sandbox_job", { request });
  } catch (error) {
    report(String(error));
  }
  state.confirm = null;
  await drawScreen();
}

function sandboxAction(label, handler, { danger = false, disabled = false } = {}) {
  const button = document.createElement("button");
  button.type = "button";
  button.textContent = t(label);
  if (danger) button.className = "danger";
  button.disabled = disabled;
  button.addEventListener("click", handler);
  return button;
}

/// A destructive action asks by being pressed twice: the first press turns it into its question.
function confirming(key, label, question, request, busy) {
  const armed = state.confirm === key;
  return sandboxAction(armed ? question : label, () => {
    if (!armed) {
      state.confirm = key;
      drawScreen();
      return;
    }
    job(request);
  }, { danger: armed, disabled: busy });
}

async function drawSandboxes(host) {
  let view;
  try {
    view = await invoke("sandboxes", {});
  } catch (error) {
    host.append(text("p", "empty", String(error)));
    return;
  }
  if (!view) return;
  const running = view.jobs.filter((j) => j.exit === null || j.exit === undefined);
  const busy = (op) => running.some((j) => j.request.op === op);
  const preparing = busy("setup");

  const hostBox = text("section", "sbx-host");
  const vm = view.client === "lima"
    ? view.vm ? `${t("Host VM")}: ${t(view.vm.toLowerCase())}` : `${t("Host VM")}: ${t("not created")}`
    : t(view.local ? "Local Incus host" : "Incus host elsewhere");
  hostBox.append(text("div", "sbx-state", vm));
  hostBox.append(text("p", "where", t(view.client === "lima"
    ? "Install Lima if needed, prepare Incus and the container image. Existing installations are reused; progress appears below."
    : view.local ? "Install and prepare local Incus and the container image. Administrator authorization may be required; progress appears below."
    : "Check the configured Incus host and prepare the container image. Progress appears below.")));
  const buttons = text("div", "sbx-actions");
  buttons.append(sandboxAction("Initialize sandbox environment", () => job({ op: "setup" }), { disabled: running.length > 0 }));
  if (view.client === "lima" && view.vm === "Running") {
    buttons.append(sandboxAction("Stop VM", () => job({ op: "down" }), { disabled: preparing || busy("down") }));
  } else if (view.client === "lima") {
    buttons.append(sandboxAction(view.vm ? "Start VM" : "Set up VM", () => job({ op: view.vm ? "up" : "setup" }), { disabled: preparing || busy("up") }));
  }
  buttons.append(
    sandboxAction("Build image", () => job({ op: "image", vm: false }), { disabled: preparing || busy("image") || !view.reachable }),
    sandboxAction("Stop idle", () => job({ op: "gc" }), { disabled: preparing || busy("gc") || !view.reachable }),
  );
  if (view.projects.some((p) => p.focused.length)) {
    buttons.append(sandboxAction("Unfocus", () => job({ op: "unfocus" }), { disabled: preparing || busy("unfocus") }));
  }
  hostBox.append(buttons);
  host.append(hostBox);

  if (!view.projects.length) {
    host.append(text("p", "empty", t("No project has a sandbox yet. A new project is asked where it runs when its first thread starts.")));
  } else {
    const list = text("div", "sbx-projects");
    for (const p of view.projects) {
      const projectBusy = preparing || p.busy;
      const row = text("div", "sbx-project");
      row.dataset.name = p.name;
      const head = text("div", "sbx-head");
      head.append(text("span", "name", p.name), text("span", `sbx-status ${p.status}`, t(p.status)));
      if (p.busy) head.append(text("span", "sbx-busy", t("working…")));
      row.append(head, text("div", "where", p.root));

      const modes = text("div", "sbx-modes");
      modes.setAttribute("role", "radiogroup");
      for (const [key, label] of PLACES) {
        const option = sandboxAction(label, () => {
          if (key !== p.mode) job({ op: "mode", root: p.root, mode: key });
        }, { disabled: projectBusy });
        option.dataset.mode = key;
        option.setAttribute("role", "radio");
        option.setAttribute("aria-checked", String(key === p.mode));
        modes.append(option);
      }
      row.append(modes);

      const reach = text("div", "sbx-reach");
      if (p.mode !== "host") {
        reach.append(text("code", null, p.url));
        if (p.address) reach.append(text("span", "where", p.address));
        for (const port of p.focused) reach.append(text("code", "sbx-port", `127.0.0.1:${port}`));
      }
      row.append(reach);

      const actions = text("div", "sbx-actions");
      if (p.mode !== "host") {
        actions.append(
          p.focused.length
            ? sandboxAction("Unfocus", () => job({ op: "unfocus" }), { disabled: projectBusy })
            : sandboxAction("Focus", () => job({ op: "focus", root: p.root }), { disabled: projectBusy }),
          sandboxAction("Snapshot", () => job({ op: "snapshot", root: p.root }), { disabled: projectBusy }),
        );
      }
      actions.append(
        confirming(`reset:${p.root}`, "Reset", "Reset? Docker data is dropped", { op: "reset", root: p.root }, projectBusy),
        confirming(`remove:${p.root}`, "Delete", "Delete? The folder is kept", { op: "remove", root: p.root }, projectBusy),
      );
      row.append(actions);
      list.append(row);
    }
    host.append(list);
  }

  host.append(drawSignIn(view));

  if (view.jobs.length) {
    const jobs = text("section", "sbx-jobs");
    jobs.append(text("h3", null, t("Recent operations")));
    for (const j of view.jobs) {
      const done = j.exit !== null && j.exit !== undefined;
      const line = text("details", "sbx-job");
      if (!done) line.open = true;
      const summary = text("summary");
      summary.append(
        text("span", "name", t(JOB_NAMES[j.request.op] || j.request.op)),
        text("span", `sbx-status ${done ? (j.exit === 0 ? "running" : "failed") : "busy"}`,
          done ? (j.exit === 0 ? t("done") : t("failed")) : t("working…")),
      );
      if (j.request.root) summary.append(text("span", "where", j.request.root));
      line.append(summary);
      if (j.tail) line.append(text("pre", null, j.tail));
      jobs.append(line);
    }
    host.append(jobs);
  }
}

/// What each agent is signed in with inside a sandbox, carried from this machine (names
/// only, never values), with the one action each needs where nothing is carried.
function drawSignIn(view) {
  const box = text("section", "sbx-auth");
  box.append(text("h3", null, t("Agent sign-in")));
  const where = { secret: t("stored key"), config: t("config"), environment: t("this Mac's environment") };
  for (const r of view.auth || []) {
    const row = text("div", "sbx-auth-row");
    row.dataset.agent = r.agent;
    row.append(text("span", "name", r.agent));
    const carried = [
      ...r.files.map((f) => `~/${f}`),
      ...r.variables.map(([name, source]) => `${name} (${where[source] || source})`),
    ];
    row.append(text("span", carried.length ? "where" : "where missing", carried.length ? carried.join(", ") : t("nothing carried")));
    if (!carried.length && r.hint) row.append(text("span", "sbx-hint", r.hint));
    box.append(row);
  }
  if (view.host_ports?.length) {
    box.append(text("p", "where", `${t("localhost inside reaches this Mac on")} ${view.host_ports.join(", ")}`));
  }
  // An API key, typed into a password field and sent straight to the keychain.
  const form = text("div", "sbx-secret");
  const name = document.createElement("input");
  name.id = "sbx-secret-name";
  name.placeholder = "GEMINI_API_KEY";
  name.value = state.secretName || "";
  const value = document.createElement("input");
  value.id = "sbx-secret-value";
  value.type = "password";
  value.placeholder = t("value");
  const typing = () => {
    state.secretName = name.value;
    state.secretTyping = Boolean(name.value || value.value);
  };
  name.addEventListener("input", typing);
  value.addEventListener("input", typing);
  const save = sandboxAction("Store key", async () => {
    const key = name.value.trim();
    if (!key || !value.value) return;
    try {
      await invoke("sandbox_secret", { name: key, value: value.value });
      value.value = "";
      state.secretName = "";
      state.secretTyping = false;
      await drawScreen();
    } catch (error) {
      report(String(error));
    }
  });
  form.append(name, value, save);
  box.append(form);
  return box;
}

const JOB_NAMES = {
  setup: "Initialize sandbox environment",
  up: "Set up VM", down: "Stop VM", image: "Build image",
  create: "Create sandbox", mode: "Change where it runs", focus: "Focus", unfocus: "Unfocus",
  snapshot: "Snapshot", reset: "Reset", remove: "Delete", gc: "Stop idle",
};

el("folder").addEventListener("click", () => {
  el("folder-menu").hidden ? openFolders() : closeFolders();
});
el("panel-toggle").append(drawn("columns"));
el("panel-toggle").addEventListener("click", (event) => {
  event.stopPropagation();
  togglePanel();
});
el("level").addEventListener("click", () => {
  el("level-menu").hidden ? openLevels() : closeLevels();
});
document.addEventListener("click", (event) => {
  if (!el("folder-picker").contains?.(event.target)) closeFolders();
  if (!el("level-picker").contains?.(event.target)) closeLevels();
});

// Notifications -------------------------------------------------------------
// Only while the window is not in front: a question opened, a conversation finished that
// nobody has read, one failed. The dock carries the open questions.
async function notify() {
  const threads = state.projects.flatMap((p) => p.threads);
  const first = state.statuses === null;
  const before = state.statuses || new Map();
  state.statuses = new Map(threads.map((th) => [th.id, th.status]));
  const away = typeof document.hasFocus === "function" ? !document.hasFocus() : false;
  const said = [];
  for (const prompt of state.prompts) {
    // The other computer tells its own person; this window is somebody else's screen.
    if ((PEER || !prompt.work_notification) && !state.asked.has(prompt.id) && !first) {
      said.push([t("Needs you"), `${prompt.thread_title || prompt.project}: ${prompt.title}`]);
    }
    state.asked.add(prompt.id);
  }
  if (!first) {
    for (const th of threads) {
      const was = before.get(th.id);
      if (was !== "working" && was !== "background") continue;
      if (th.status === "unread" && (PEER || !th.work_completion_notice)) {
        said.push([t("Finished"), th.title || t("New conversation")]);
      }
      if (th.status === "failed") said.push([t("Failed"), th.title || t("New conversation")]);
    }
  }
  // A mention is addressed to the person, so it is announced whether or not the window is in
  // front, unless it is in the conversation being looked at: there it is simply seen.
  const mentioned = [];
  for (const m of state.mentions) {
    if (state.mentionsSeen.has(m.message_id)) continue;
    state.mentionsSeen.add(m.message_id);
    const inView = m.thread_id === state.thread && !away;
    if (!first && !inView) {
      mentioned.push([
        t("{who} mentioned you").replace("{who}", seatLabel(threadRow(m.thread_id), m.member || m.who)),
        String(m.text || "").split("\n").find((line) => line.trim()) || "",
      ]);
    }
  }
  if (!away && state.thread && state.mentions.some((m) => m.thread_id === state.thread)) {
    await call("see_mentions", { thread: state.thread });
    state.mentions = state.mentions.filter((m) => m.thread_id !== state.thread);
  }
  await call("badge", { count: state.prompts.length + state.mentions.length });
  for (const [title, body] of mentioned) {
    await call("notify", { title: PEER ? `${PEER.name} · ${title}` : title, body, sound: state.sound });
  }
  if (!away) return;
  for (const [title, body] of said) {
    await call("notify", { title: PEER ? `${PEER.name} · ${title}` : title, body, sound: state.sound });
  }
}

// Nothing moves in a window nobody can see: its animations would keep the graphics processor at
// work for as long as an agent does.
// Whether nobody can be looking. The system's word alone is not enough: a window that has the
// keys, or that a pointer has just moved over, is in front of someone whatever it says, and a
// watched page stood still at the size of a pane long gone (2026-12-25).
let touchedAt = -Infinity;
for (const kind of ["pointermove", "pointerdown", "keydown", "wheel", "focus"]) {
  window.addEventListener(kind, () => { touchedAt = performance.now(); markUnseen(); }, { capture: true, passive: true });
}
const outOfSight = () => Boolean(document.hidden) &&
  !(typeof document.hasFocus === "function" && document.hasFocus()) && performance.now() - touchedAt > 10000;
const markUnseen = () => document.documentElement?.toggleAttribute?.("data-unseen", outOfSight());
document.addEventListener?.("visibilitychange", markUnseen);

async function workNotificationTick() {
  const focused = document.hasFocus() && !document.hidden;
  const viewing = focused && !state.office && !state.settings && !state.panel && state.view?.thread.id === state.thread
    ? state.thread : null;
  const timeline = el("timeline");
  const bounds = timeline.getBoundingClientRect();
  const targets = viewing ? Array.from(timeline.querySelectorAll("[data-prompt], .turn[data-turn]"))
    .filter((row) => {
      const box = row.getBoundingClientRect();
      // To have seen a completed turn, the result end must have reached the viewport.
      return box.height > 0 && (row.dataset.prompt
        ? box.top < bounds.bottom && box.bottom > bounds.top
        : state.view.thread.status !== "working" && box.bottom > bounds.top && box.bottom <= bounds.bottom + 1);
    })
    .map((row) => row.dataset.prompt || row.dataset.turn).slice(-100) : [];
  await call("desktop_work_notifications", { view: {
    focused, viewing, targets, viewedThrough: state.workViewAt ?? 0,
    sound: state.sound, japanese: LANG.startsWith("ja"),
  } });
}

async function goToWorkNotice(id) {
  const notice = await call("work_notice", { id });
  if (!notice) return;
  await select(notice.thread);
  showTab("chat");
  if (notice.kind !== "action") {
    showTurn(notice.target);
  } else {
    const prompt = Array.from(el("timeline").querySelectorAll("[data-prompt]"))
      .find((card) => card.dataset.prompt === notice.target);
    if (prompt) prompt.scrollIntoView({ block: "center" });
    else report(t("This request is no longer pending."));
  }
  await call("see_work_notice", { id });
}

// This computer's own work, so its own window's to announce.
if (!PEER && window.__TAURI__?.event?.listen) {
  window.__TAURI__.event.listen("orochi-work-notice", ({ payload }) => void goToWorkNotice(payload));
  window.addEventListener("focus", workNotificationTick);
  window.addEventListener("blur", workNotificationTick);
  setInterval(workNotificationTick, 2000);
  void workNotificationTick();
}

function openThread() {
  return state.projects.flatMap((p) => p.threads).find((th) => th.id === state.thread);
}

// Markdown ------------------------------------------------------------------
// What agents write is Markdown. It is drawn as elements built here, never as HTML handed to
// the page: an agent's text is data, and nothing in it can become markup. Only what agents
// actually write: headings, paragraphs, lists, code, emphasis, links, media, quotes, tables, rules.
function markdown(source) {
  const host = text("div", "md");
  const written = String(source ?? "").replace(/\r\n?/g, "\n");
  nearby = foldersIn(written);
  blocks(written.split("\n"), host);
  nearby = [];
  return host;
}

const FENCE = /^\s*(```|~~~)\s*([\w+#.-]*)\s*$/;
const HEADING = /^\s{0,3}(#{1,6})\s+(.*?)\s*#*\s*$/;
const RULE = /^\s{0,3}([-*_])(\s*\1){2,}\s*$/;
const ITEM = /^(\s*)([-*+]|\d{1,9}[.)])\s+(.*)$/;
const QUOTE = /^\s{0,3}>\s?(.*)$/;
const ROW = /^\s*\|.*\|\s*$/;
const DIVIDER = /^\s*\|?\s*:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)*\|?\s*$/;

function blocks(lines, host) {
  let index = 0;
  let paragraph = [];
  const flush = () => {
    if (!paragraph.length) return;
    const node = text("p");
    paragraph.forEach((line, n) => {
      if (n) node.append(document.createElement("br"));
      inline(line.trim(), node);
    });
    host.append(node);
    paragraph = [];
  };
  while (index < lines.length) {
    const line = lines[index];
    let match;
    if ((match = line.match(FENCE))) {
      flush();
      const close = match[1];
      const body = [];
      index++;
      while (index < lines.length && !lines[index].trim().startsWith(close)) body.push(lines[index++]);
      index++;
      const pre = text("pre", "code");
      const code = text("code", null, body.join("\n"));
      if (match[2]) code.dataset.lang = match[2];
      pre.append(code);
      host.append(codeBlock(pre, body.join("\n"), match[2]));
      continue;
    }
    if (!line.trim()) {
      flush();
      index++;
      continue;
    }
    if ((match = line.match(HEADING))) {
      flush();
      const node = text(`h${Math.min(match[1].length + 2, 6)}`);
      inline(match[2], node);
      host.append(node);
      index++;
      continue;
    }
    if (RULE.test(line) && !paragraph.length) {
      flush();
      host.append(document.createElement("hr"));
      index++;
      continue;
    }
    if (ROW.test(line) && DIVIDER.test(lines[index + 1] || "")) {
      flush();
      const cells = (row) => row.trim().replace(/^\||\|$/g, "").split("|").map((c) => c.trim());
      const table = text("table");
      const head = text("tr");
      for (const cell of cells(line)) {
        const th = text("th");
        inline(cell, th);
        head.append(th);
      }
      table.append(head);
      index += 2;
      while (index < lines.length && ROW.test(lines[index])) {
        const row = text("tr");
        for (const cell of cells(lines[index])) {
          const td = text("td");
          inline(cell, td);
          row.append(td);
        }
        table.append(row);
        index++;
      }
      host.append(table);
      continue;
    }
    if (QUOTE.test(line)) {
      flush();
      const quoted = [];
      while (index < lines.length && (match = lines[index].match(QUOTE))) {
        quoted.push(match[1]);
        index++;
      }
      const node = text("blockquote");
      blocks(quoted, node);
      host.append(node);
      continue;
    }
    if ((match = line.match(ITEM))) {
      flush();
      index = list(lines, index, host);
      continue;
    }
    paragraph.push(line);
    index++;
  }
  flush();
}

/// A list from `start`, and the index after it. An item's deeper-indented lines are its own
/// (a nested list, or its paragraph going on).
function list(lines, start, host) {
  const first = lines[start].match(ITEM);
  const indent = first[1].length;
  const ordered = /\d/.test(first[2]);
  const node = text(ordered ? "ol" : "ul");
  if (ordered && parseInt(first[2], 10) !== 1) node.setAttribute("start", String(parseInt(first[2], 10)));
  let index = start;
  while (index < lines.length) {
    const match = lines[index].match(ITEM);
    if (!match || match[1].length !== indent || /\d/.test(match[2]) !== ordered) break;
    const item = text("li");
    const own = [match[3]];
    index++;
    while (index < lines.length && lines[index].trim()) {
      const deeper = lines[index].match(/^(\s*)/)[1].length > indent;
      if (!deeper) break;
      own.push(lines[index].slice(Math.min(indent + 2, lines[index].length - lines[index].trimStart().length)));
      index++;
    }
    const nested = own.slice(1).some((l) => ITEM.test(l));
    if (!nested) {
      own.forEach((line, n) => {
        if (n) item.append(document.createElement("br"));
        inline(line.trim(), item);
      });
    } else {
      blocks(own, item);
    }
    node.append(item);
    // A blank line between items of one list does not end it.
    if (index < lines.length && !lines[index].trim() && ITEM.test(lines[index + 1] || "")) {
      const next = lines[index + 1].match(ITEM);
      if (next[1].length === indent && /\d/.test(next[2]) === ordered) index++;
    }
  }
  host.append(node);
  return index;
}

/// The names a post being drawn mentions: only a sent post shows them as chips, a draft stays
/// the plain text it is typed as.
let chipped = new Set();

/// Text with the mentions of the post in hand drawn as chips.
function plain(host, value) {
  if (!chipped.size) return words(host, value);
  let at = 0;
  for (const match of value.matchAll(/(?<![\p{L}\p{N}_.@-])@([\p{L}\p{N}_.-]+)/gu)) {
    const name = match[1].replace(/[_.-]+$/, "");
    if (!chipped.has(lowered(name))) continue;
    if (match.index > at) words(host, value.slice(at, match.index));
    const chip = text("span", "mention-chip", `@${name}`);
    if (lowered(name) === "you") chip.dataset.you = "true";
    host.append(chip);
    at = match.index + name.length + 1;
  }
  if (at < value.length) words(host, value.slice(at));
}

/// Code, links, images, bold, italic and strikethrough within one line, as DOM elements.
const INLINE = /(`+)([\s\S]*?[^`])\1(?!`)|!?\[([^\]]*)\]\((<[^>]+>|[^)\s]+)(?:\s+"[^"]*")?\)|\*\*([^*]+)\*\*|__([^_]+)__|~~([^~]+)~~|\*([^*\s][^*]*?)\*|(?<![\w])_([^_\s][^_]*?)_(?![\w])|(https?:\/\/[^\s<>()]+[^\s<>().,;:!?'"])/g;

function inline(line, host) {
  let at = 0;
  for (const match of line.matchAll(INLINE)) {
    if (match.index > at) plain(host, line.slice(at, match.index));
    at = match.index + match[0].length;
    if (match[1]) {
      const said = match[2].trim();
      const code = text("code", null, said);
      if (/^https?:\/\/[^\s<>]+$/i.test(said)) pressable(code, (at) => chooseAddress(at, said));
      else offerPath(code, said);
      host.append(code);
    } else if (match[3] !== undefined) {
      host.append(link(match[3], match[4].replace(/^<|>$/g, ""), match[0].startsWith("!")));
    } else if (match[5] || match[6]) {
      const node = text("strong");
      inline(match[5] || match[6], node);
      host.append(node);
    } else if (match[7]) {
      const node = text("s");
      inline(match[7], node);
      host.append(node);
    } else if (match[8] || match[9]) {
      const node = text("em");
      inline(match[8] || match[9], node);
      host.append(node);
    } else if (match[10]) {
      host.append(link(match[10], match[10]));
    }
  }
  if (at < line.length) plain(host, line.slice(at));
}

// Keep a few bounded file previews briefly, to avoid disk reads on every streamed token.
const mediaCache = new Map();
function localMedia(thread, path) {
  const key = `${thread}:${path}`;
  const cached = mediaCache.get(key);
  if (cached && Date.now() - cached.at < 5000) return cached.value;
  const value = quietly("tree_media", { thread, path });
  mediaCache.set(key, { at: Date.now(), value });
  if (mediaCache.size > 4) mediaCache.delete(mediaCache.keys().next().value);
  return value;
}

function fileTarget(target) {
  let line = null;
  target = target.replace(/:(\d+)(?::\d+)?$/, (_, n) => { line = Number(n); return ""; });
  target = target.replace(/#L(\d+)(?:-L?\d+)?$/, (_, n) => { line = Number(n); return ""; });
  try { target = decodeURIComponent(target); } catch { return null; }
  if (/^[a-z][a-z0-9+.-]*:/i.test(target)) {
    if (!target.startsWith("file:///")) return null;
    target = target.slice(7);
  }
  const path = inTree(target);
  if (!path || path.split("/").some((part) => part === ".." || part === ".git")) return null;
  return { path, line };
}

function mediaKind(target) {
  const path = target.split(/[?#]/)[0];
  if (/\.(png|jpe?g|gif|webp|svg|bmp|avif)$/i.test(path)) return "image";
  if (/\.(mp4|m4v|webm|mov)$/i.test(path)) return "video";
  if (/\.(mp3|m4a|wav|ogg|flac)$/i.test(path)) return "audio";
  return null;
}

function remoteMedia(target) {
  return /^https:\/\//i.test(target) ||
    /^http:\/\/(?:localhost|127\.0\.0\.1|\[::1\])(?::\d+)?(?:\/|$)/i.test(target) ||
    /^data:image\/(?:png|jpeg|gif|webp|bmp|avif);base64,[a-z0-9+/=]+$/i.test(target);
}

function enlargeImage(src, label, trigger) {
  const overlay = text("div", "media-overlay");
  overlay.setAttribute("role", "dialog");
  overlay.setAttribute("aria-modal", "true");
  overlay.setAttribute("aria-label", label || t("Image preview"));
  const close = text("button", "media-close", t("Close"));
  close.type = "button";
  const image = document.createElement("img");
  image.setAttribute("src", src);
  image.setAttribute("alt", label);
  const dismiss = () => {
    overlay.remove();
    document.removeEventListener("keydown", onKey);
    trigger.focus?.();
  };
  const onKey = (event) => {
    if (event.key === "Escape") dismiss();
    if (event.key === "Tab") { event.preventDefault(); close.focus?.(); }
  };
  close.addEventListener("click", dismiss);
  overlay.addEventListener("click", (event) => { if (event.target === overlay) dismiss(); });
  document.addEventListener("keydown", onKey);
  overlay.append(close, image);
  el("app").append(overlay);
  close.focus?.();
}

/// A place in the window a message links to: `orochi://thread/<id>`, `orochi://project/<id>`.
function appLink(target) {
  const match = /^orochi:\/\/(thread|project)\/([A-Za-z0-9_-]{1,80})$/.exec(target.trim());
  return match ? { kind: match[1], id: match[2] } : null;
}

function goTo(place) {
  if (place.kind === "thread") return select(place.id);
  const project = state.navigationProjects.find((row) => row.id === place.id);
  if (project) return openWorkspace(project);
  report(t("That project is not here any more"));
}

function link(label, target, imageSyntax = false) {
  // One the message links to is drawn at the link.
  if (previews && (imageSyntax || mediaKind(target))) previews.seen.add(fileTarget(target)?.path);
  if (appLink(target) || !(imageSyntax || mediaKind(target))) return makeLink(label, target, imageSyntax);
  return carried(`link\n${state.thread}\n${imageSyntax}\n${label}\n${target}`, () => makeLink(label, target, imageSyntax));
}
function makeLink(label, target, imageSyntax) {
  const place = appLink(target);
  if (place) {
    const open = text("button", "app-link", `${label || target} ›`);
    open.type = "button";
    open.addEventListener("click", () => goTo(place));
    return open;
  }
  const file = fileTarget(target);
  const kind = imageSyntax ? "image" : mediaKind(target);
  const thread = state.thread;
  const host = text("span", kind ? "attachment" : "link");
  host.setAttribute("title", target);
  menuOn(host, (event) => (event.target?.closest?.("img, video, audio") ? [] : linkMenu(target, file, thread)), { selectable: true });
  if (file && thread) {
    const button = text("button", "attachment-file", label || file.path);
    button.type = "button";
    pressable(button, async (at) => {
      const found = await locate(thread, file.path);
      if (state.thread !== thread) return;
      if (found) choosePlace(at, thread, found, file.line);
      else openMenu(at, [{ head: `${file.path} — ${t("not there")}` }, { key: "copy", label: "Copy path", icon: "copy", run: () => copyText(file.path) }]);
    });
    host.append(button);
  } else if (!imageSyntax && /^(?:https?:\/\/|mailto:)./i.test(target)) {
    const open = text("a", "web-link", label || target);
    open.setAttribute("href", target);
    host.append(pressable(open, (at) => chooseAddress(at, target)));
  } else {
    const said = text("span", null, label || target);
    // A file of this machine outside the conversation's folder.
    if (!imageSyntax && /^(?:file:\/\/)?~?\//i.test(target)) offerPath(said, target.replace(/^file:\/\//i, ""));
    host.append(said);
  }
  if (!kind || (!file && !remoteMedia(target))) return host;
  let missing = null;
  const failed = () => {
    if (missing) return;
    missing = text("span", "attachment-error", t("Preview unavailable"));
    host.append(missing);
  };
  let shown = null;
  let node = null;
  const draw = (src) => {
    missing?.remove();
    missing = null;
    shown = src;
    const media = document.createElement(kind === "image" ? "img" : kind);
    node = media;
    media.className = "attachment-media";
    media.setAttribute("src", src);
    media.addEventListener("error", () => {
      (kind === "image" ? media.parentNode : media)?.remove();
      node = null;
      failed();
    });
    if (kind === "image") {
      media.setAttribute("alt", label || target);
      media.setAttribute("loading", "lazy");
      const button = text("button", "attachment-image");
      button.type = "button";
      button.setAttribute("aria-label", t("Image preview"));
      button.addEventListener("click", () => enlargeImage(shown, label || target, button));
      button.append(media);
      host.append(button);
    } else {
      media.setAttribute("controls", "");
      media.setAttribute("preload", "metadata");
      host.append(media);
    }
  };
  if (file && thread) {
    const usable = (result) => result?.data && result.mime.startsWith(`${kind}/`);
    let readAt = Date.now();
    localMedia(thread, file.path).then((result) => (usable(result) ? draw(result.data) : failed()));
    // Kept, it still follows its file: a picture written over is swapped in place, the old one
    // standing until the new one has been read, and one that was missing is looked for again. A
    // recording being watched is left be.
    host.refreshMedia = () => {
      if ((kind !== "image" && node) || Date.now() - readAt < 5000) return;
      readAt = Date.now();
      localMedia(thread, file.path).then((result) => {
        if (!usable(result) || result.data === shown) return;
        if (!node) return draw(result.data);
        shown = result.data;
        node.setAttribute("src", shown);
      });
    };
  } else {
    draw(target);
  }
  return host;
}

// Status bar ----------------------------------------------------------------
// What each account has left and when it resets, and how many conversations need what —
// always on screen, because routing turns on the first and supervising on the second.
function accountProvider(agent) {
  const name = String(agent || "").toLowerCase();
  if (/claude|anthropic/.test(name)) return "anthropic";
  if (/codex|openai|gpt/.test(name)) return "openai";
  if (/gemini|antigravity|google/.test(name)) return "google";
  if (name === "muse-code" || name === "muse") return "meta";
  for (const project of state.projects || []) {
    for (const thread of project.threads || []) {
      const hit = (thread.agents || []).find((m) => m.agent === agent && m.provider);
      if (hit) return hit.provider;
    }
  }
  return "other";
}

const accountRefresh = el("account-refresh");
const accountRefreshIcon = drawn("refresh");
accountRefreshIcon.setAttribute("aria-hidden", "true");
accountRefresh.append(accountRefreshIcon);

function showAccountRefresh(busy) {
  const label = t(busy ? "Refreshing account usage…" : "Refresh account usage");
  accountRefresh.title = label;
  accountRefresh.setAttribute("aria-label", label);
  accountRefresh.setAttribute("aria-busy", String(busy));
  accountRefresh.setAttribute("aria-disabled", String(busy));
}

async function refreshAccountUsage() {
  if (state.agentsBusy) return;
  state.agentsBusy = true;
  state.agentsAt = Date.now();
  showAccountRefresh(true);
  try {
    await call("refresh_quota", {});
    state.agents = (await call("agents", {})) ?? state.agents;
  } finally {
    state.agentsBusy = false;
    showAccountRefresh(false);
    drawStatus();
  }
}

showAccountRefresh(false);
accountRefresh.addEventListener("click", () => refreshAccountUsage());

function drawStatus() {
  const host = text("div");
  const byAgent = new Map();
  for (const row of state.agents) {
    const known = byAgent.get(row.agent) || { agent: row.agent, cooling: 0, window: null, own: [], tiers: [], credits: new Map() };
    if (row.model === "*" && row.cooling > known.cooling) known.cooling = row.cooling;
    for (const [pool, balance] of row.credits || []) {
      if (!known.credits.has(pool)) known.credits.set(pool, balance);
    }
    // The first meter is the account's own allowance. A window that does not route (Claude's Fable
    // week) is one tier's pool: it has a meter of its own beside it, named for the tier, and is
    // never taken for the account's.
    known.own = [];
    known.tiers = [];
    for (const [bucket, remaining, reset, routes] of row.windows || []) {
      if (!routes) {
        known.own.push(`${bucket} ${Math.round((1 - remaining) * 100)}%`);
        const tier = /^seven_day_([a-z]+)$/.exec(bucket)?.[1];
        if (tier) known.tiers.push([tier, remaining, reset]);
        continue;
      }
      if (!known.window || remaining < known.window[0]) known.window = [remaining, reset];
    }
    byAgent.set(row.agent, known);
  }
  for (const known of byAgent.values()) {
    if (!known.cooling && !known.window && !known.tiers.length && !known.credits.size) continue;
    const node = text(PEER ? "span" : "button", "account");
    if (!PEER) node.type = "button";
    node.append(face(known.agent, accountProvider(known.agent)));
    node.append(text("span", "name", known.agent));
    for (const balance of known.credits.values()) {
      const amount = Number(balance);
      const formatted = Number.isFinite(amount)
        ? amount.toLocaleString(undefined, { maximumFractionDigits: 1 })
        : balance;
      node.append(text("span", "credit-balance", `${formatted} ${t("credits")}`));
    }
    if (known.cooling) {
      node.append(text("span", "used", `${t("cooling")} ${span(known.cooling * 1000)}`));
      node.dataset.tight = "true";
    } else {
      // One reading of a pool: its bar and how much is used, and when it comes back.
      const meterOf = (remaining, reset, label) => {
        const used = Math.round((1 - remaining) * 100);
        if (label) node.append(text("span", "sublabel", label));
        const meter = text("span", "meter");
        const fill = text("span");
        fill.style.width = `${Math.min(100, Math.max(0, used))}%`;
        meter.append(fill);
        node.append(meter);
        const spent = text("span", "used", `${used}%`);
        // Each pool is its own: one that is nearly or wholly used is red, whatever the other says.
        meter.dataset.level = spent.dataset.level = used >= 90 ? "high" : "ok";
        node.append(spent);
        // A reset already past says nothing about when this one comes back.
        if (reset && reset * 1000 > Date.now()) node.append(text("span", "reset", span(reset * 1000 - Date.now())));
        return used;
      };
      // Two pools are two readings, named, so neither is mistaken for the other.
      const many = known.tiers.length > 0 && known.window;
      if (known.window) meterOf(known.window[0], known.window[1], many ? t("all models") : "");
      for (const [tier, remaining, reset] of known.tiers) {
        meterOf(remaining, reset, tier.charAt(0).toUpperCase() + tier.slice(1));
      }
    }
    if (known.own.length) node.title = known.own.join(" · ");
    if (!PEER) node.addEventListener("click", () => openPanel("agents"));
    host.append(node);
  }
  settleRows(el("accounts"), host);
  const counts = text("div");
  const threads = state.projects.flatMap((p) => p.threads);
  const count = (status) => threads.filter((th) => th.status === status).length;
  const needs = count("needs_you");
  for (const [status, label] of [
    ["working", "working"],
    ["background", "Team working"],
    ["needs_you", "needs you"],
  ]) {
    const n = count(status);
    if (!n) continue;
    const button = text("button", null, `${n} ${t(label)}`);
    button.type = "button";
    button.addEventListener("click", () => openPanel("activity"));
    counts.append(button);
  }
  settleRows(el("counts"), counts);
  el("activity-count").textContent = needs ? String(needs) : "";
}

// Activity ------------------------------------------------------------------
// Every conversation, by what it needs from the person looking: the one screen that answers
// "what needs me" without opening each thread.
const BUCKETS = [
  ["Needs you", (th) => th.status === "needs_you"],
  ["Working", (th) => th.status === "working" || th.status === "queued"],
  ["Team working", (th) => th.status === "background"],
  [STATES.held, (th) => th.status === "held"],
  ["Done", () => true],
];

function drawActivity(host) {
  const tools = text("div", "activity-tools");
  const unread = document.createElement("button");
  unread.type = "button";
  unread.textContent = t("Unread only");
  unread.setAttribute("aria-pressed", String(state.unreadOnly));
  unread.addEventListener("click", () => {
    state.unreadOnly = !state.unreadOnly;
    drawScreen();
  });
  const read = document.createElement("button");
  read.type = "button";
  read.textContent = t("Mark all read");
  read.addEventListener("click", async () => {
    for (const th of state.projects.flatMap((p) => p.threads)) {
      if (th.unread > 0) await call("seen", { thread: th.id });
    }
    await refresh(false);
  });
  const clear = document.createElement("button");
  clear.type = "button";
  clear.textContent = t("Clear done");
  tools.append(unread, read, clear);
  host.append(tools);

  const all = state.projects.flatMap((p) => p.threads.map((th) => ({ ...th, where: p.name })));
  const placed = new Set();
  const done = [];
  for (const [name, fits] of BUCKETS) {
    const rows = all.filter((th) => !placed.has(th.id) && fits(th));
    for (const th of rows) placed.add(th.id);
    const shown = rows.filter(
      (th) =>
        (!state.unreadOnly || th.unread > 0) &&
        !(name === "Done" && state.cleared.get(th.id) === th.updated_at),
    );
    if (name === STATES.held && !shown.length) continue;
    if (name === "Done") done.push(...shown);
    const bucket = text("section", "bucket");
    bucket.dataset.bucket = name;
    const heading = text("h3", null, t(name));
    if (shown.length) heading.append(text("span", "count", String(shown.length)));
    bucket.append(heading);
    if (!shown.length) {
      bucket.dataset.empty = "true";
      bucket.append(text("p", "empty", t("Nothing here.")));
    }
    for (const th of shown) {
      const row = document.createElement("button");
      row.type = "button";
      row.className = "row";
      row.append(drawn(MARKS[th.status] || "circle", "state"));
      const title = th.title || t("New conversation");
      row.title = th.status === "held" && th.held_until
        ? title + " · " + new Date(th.held_until * 1000).toLocaleString() : title;
      row.append(text("span", "name", title));
      if (th.unread > 0) row.append(text("span", "unread", String(th.unread)));
      row.append(text("span", "where", th.where));
      row.append(text("span", "since", since(th.running_since || th.updated_at)));
      row.addEventListener("click", () => {
        closePanel();
        select(th.id);
      });
      menuOn(row, () => threadMenuFor(th.id));
      bucket.append(row);
      for (const live of state.live.filter((s) => s.thread_id === th.id)) {
        if (!live.lead) {
          const child = text("div", "child");
          child.append(text("span", "name", live.role));
          if (live.title) child.append(text("span", "title", live.title));
          child.append(text("span", "since", since(live.started_at)));
          bucket.append(child);
        }
        for (const item of tasksOf(live)) {
          const child = text("div", live.lead ? "child" : "child task");
          child.append(text("span", "name", t("sub-agent")));
          if (item.title) child.append(text("span", "title", item.title.replace(/^Task:\s*/, "")));
          child.append(text("span", "since", since(item.started_at)));
          bucket.append(child);
        }
      }
    }
    host.append(bucket);
  }
  clear.disabled = !done.length;
  clear.addEventListener("click", () => {
    const before = new Map(state.cleared);
    for (const th of done) state.cleared.set(th.id, th.updated_at);
    remember("cleared", [...state.cleared]);
    drawScreen();
    const undo = document.createElement("button");
    undo.type = "button";
    undo.textContent = t("Undo");
    undo.addEventListener("click", () => {
      state.cleared = before;
      remember("cleared", [...state.cleared]);
      el("notice").replaceChildren();
      drawScreen();
    });
    el("notice").replaceChildren(undo);
  });
}

// Palette -------------------------------------------------------------------
// Cmd-K: one field for everything the window can do or go to — commands, conversations by
// name, files of the conversation in view, then conversations by what was said in them.
// Whatever can be clicked somewhere can be reached from here without knowing where.
const palette = { query: "", at: 0, rows: [], asked: 0, timer: null, said: [], files: [], only: null };

/// A real button is clicked; the test page's has no `click`.
const press = (node) => (node?.click ? node.click() : node?.dispatch?.("click"));
const MOD = /Mac|iPhone|iPad/.test((typeof window !== "undefined" && window.navigator?.platform) || "Mac") ? "⌘" : "Ctrl+";

function paletteCommands() {
  const inThread = Boolean(tabs.thread) && !state.office && !state.settings;
  const conversation = inThread && !state.workspace;
  const go = (pane) => () => { leavePages(); showPane(pane); };
  const list = [
    ["new-thread", "New thread", "square-pen", null, () => press(el("new-thread"))],
    !PEER && ["add-project", "Add a project", "plus", null, () => addProject()],
    ["office", "Office", "building", null, () => press(el("office-btn"))],
    ["activity", "Activity", "activity", null, () => openActivity()],
    !PEER && ["mobile", "Mobile", "phone", null, () => press(el("mobile-btn"))],
    ["brain", "Orochi Brain", "sparkles", null, () => press(el("assistant-btn"))],
    !PEER && ["settings", "Settings", "settings", `${MOD},`, () => openPanel("settings")],
    ["shortcuts", "Keyboard shortcuts", "square", `${MOD}/`, () => openShortcuts()],
    inThread && ["file", "Find a file…", "file", `${MOD}P`, () => openQuickOpen()],
    !PEER && inThread && ["terminal", "New terminal tab", "terminal", null, () => openTerminalTab()],
    !PEER && inThread && ["browser", "New browser tab", "globe", null, () => openBrowserTab()],
    !PEER && inThread && ["simulator", "Open the simulator", "phone", null, () => openSimulatorTab()],
    inThread && ["split", "Split or join the view", "columns", `${MOD}\\`, () => toggleSplit()],
    conversation && ["pane-team", "Show the team", "users", null, go("team")],
    conversation && ["pane-work", "Show the work", "git-branch", null, go("work")],
    inThread && ["pane-changes", "Show changes", "pencil", null, go("changes")],
    conversation && ["pane-board", "Show the board", "columns", null, go("board")],
    inThread && ["pane-files", "Show files", "folder", null, go("files")],
    conversation && !el("interrupt").hidden && ["stop", "Stop the agent", "pause", "Esc", () => press(el("interrupt"))],
    ["theme-system", "Theme: follow the system", "circle", null, () => setTheme("system")],
    ["theme-light", "Theme: light", "circle", null, () => setTheme("light")],
    ["theme-dark", "Theme: dark", "circle-dot", null, () => setTheme("dark")],
    ["usage", "Refresh account usage", "refresh", null, () => refreshAccountUsage()],
    !PEER && ["update", "Check for updates", "refresh", null, () => checkUpdate()],
    ...SETTINGS_PAGES.filter(([page]) => !PEER && page !== "sep").map(([page, label]) =>
      [`settings-${page}`, label, "settings", null, () => (page === "setup" ? openSetup() : openSettings(page)), "Settings"]),
  ];
  return list.filter(Boolean).map(([id, label, icon, keys, run, group]) => ({ id, label, icon, keys, run, group }));
}

/// Out of a page that covers the conversation, back to the conversation.
function leavePages() {
  closeSettings();
  closeActivity();
  closeAssistant();
  closeIssues();
}

/// How well `query` fits `words`: best at the start, then at the start of a word, then
/// anywhere inside; every word of the query has to be there. Letters merely in order are
/// not a fit — they find everything.
function fits(query, words) {
  const w = words.toLowerCase();
  let total = 0;
  for (const q of query.toLowerCase().split(/\s+/).filter(Boolean)) {
    const at = w.indexOf(q);
    if (at < 0) return 0;
    total += at === 0 ? 100 : /[\s/._:-]/.test(w[at - 1]) ? 80 : 60;
  }
  return total;
}

function paletteRows() {
  const q = palette.query.trim();
  const rows = [];
  const threads = state.navigationProjects.flatMap((p) => p.threads.map((thread) => ({ thread, project: p.name })));
  const conversation = ({ thread, project }) => ({
    kind: "thread", icon: "message", label: thread.title || t("New conversation"), hint: project,
    run: () => select(thread.id),
  });
  if (!q) {
    const recent = threads.filter((x) => x.thread.id !== state.thread)
      .sort((a, b) => (b.thread.updated_at || 0) - (a.thread.updated_at || 0)).slice(0, 6);
    if (recent.length) rows.push({ head: t("Recent conversations") }, ...recent.map(conversation));
    rows.push({ head: t("Commands") });
    for (const c of paletteCommands().filter((c) => !c.group)) {
      rows.push({ kind: "command", icon: c.icon, label: t(c.label), keys: c.keys, run: c.run });
    }
    return rows;
  }
  const ranked = (items, words) => items
    .map((item) => [Math.max(...words(item).map((w) => fits(q, w))), item])
    .filter(([score]) => score > 0)
    .sort((a, b) => b[0] - a[0])
    .map(([, item]) => item);
  const found = ranked(paletteCommands(), (c) => [c.label, t(c.label), c.group ? `${t(c.group)} ${t(c.label)}` : ""]).slice(0, 7);
  if (found.length) {
    rows.push({ head: t("Commands") });
    for (const c of found) {
      rows.push({ kind: "command", icon: c.icon, label: t(c.label), hint: c.group ? t(c.group) : null, keys: c.keys, run: c.run });
    }
  }
  const named = ranked(threads, (x) => [x.thread.title || "", x.project]).slice(0, 7);
  if (named.length) rows.push({ head: t("Conversations") }, ...named.map(conversation));
  if (palette.files.length) {
    rows.push({ head: t("Files") });
    for (const hit of palette.files.slice(0, 7)) {
      const cut = hit.path.lastIndexOf("/");
      rows.push({
        kind: "file", icon: "file", label: hit.path.slice(cut + 1), hint: cut > 0 ? hit.path.slice(0, cut) : null,
        run: () => { leavePages(); openFileTab(hit.path, { line: hit.line ?? null, preview: true }); },
      });
    }
  }
  const told = new Set(named.map((x) => x.thread.id));
  const said = palette.said.filter((hit) => hit.snippet || !told.has(hit.thread_id)).slice(0, 7);
  if (said.length) {
    rows.push({ head: t("Said in conversations") });
    for (const hit of said) {
      rows.push({
        kind: "said", icon: "search", label: hit.title || t("New conversation"), hint: hit.project, snippet: hit.snippet,
        run: () => select(hit.thread_id),
      });
    }
  }
  return rows;
}

function drawPaletteRows(list) {
  palette.rows = paletteRows();
  const picks = palette.rows.filter((row) => !row.head);
  palette.at = Math.max(0, Math.min(palette.at, picks.length - 1));
  list.replaceChildren();
  if (!picks.length) {
    list.append(text("p", "empty", t("Nothing here.")));
    return;
  }
  let index = 0;
  for (const item of palette.rows) {
    if (item.head) {
      list.append(text("div", "palette-head", item.head));
      continue;
    }
    const mine = index++;
    const row = document.createElement("button");
    row.type = "button";
    row.className = "row";
    row.dataset.kind = item.kind;
    row.setAttribute("role", "option");
    row.setAttribute("aria-selected", String(mine === palette.at));
    row.append(drawn(item.icon, "icon"), text("span", "name", item.label));
    if (item.hint) row.append(text("span", "where", item.hint));
    if (item.keys) row.append(text("kbd", "keys", item.keys));
    if (item.snippet) row.append(text("div", "snippet", item.snippet));
    row.addEventListener("click", () => runPalette(item));
    row.addEventListener("pointermove", () => {
      if (palette.at === mine) return;
      palette.at = mine;
      for (const [i, other] of list.querySelectorAll(".row").entries()) other.setAttribute("aria-selected", String(i === mine));
    });
    list.append(row);
  }
  list.querySelectorAll(".row")[palette.at]?.scrollIntoView?.({ block: "nearest" });
}

function runPalette(item) {
  closePanel();
  item.run();
}

function drawSearch(host) {
  const box = document.createElement("input");
  box.id = "search-box";
  box.setAttribute("placeholder", t("Search conversations, files and commands…"));
  box.setAttribute("aria-label", t("Search conversations, files and commands…"));
  box.setAttribute("autocomplete", "off");
  box.setAttribute("spellcheck", "false");
  box.value = palette.query = state.query || "";
  palette.at = 0;
  palette.said = [];
  palette.files = [];
  const list = text("div", "search-results");
  list.setAttribute("role", "listbox");
  box.addEventListener("input", () => {
    state.query = palette.query = box.value;
    palette.at = 0;
    const asked = ++palette.asked;
    const q = box.value.trim();
    if (!q) {
      palette.said = [];
      palette.files = [];
    } else {
      // What was said and what is on disk are asked for; names and commands are already here.
      call("search", { query: box.value }).then((hits) => {
        if (asked !== palette.asked) return;
        palette.said = hits || [];
        drawPaletteRows(list);
      });
      if (tabs.thread && q.length >= 2) {
        quietly("tree_find", { thread: tabs.thread, query: q, by: "name", limit: 20 }).then((hits) => {
          if (asked !== palette.asked) return;
          palette.files = hits || [];
          drawPaletteRows(list);
        });
      } else {
        palette.files = [];
      }
    }
    drawPaletteRows(list);
  });
  box.addEventListener("keydown", (event) => {
    const picks = palette.rows.filter((row) => !row.head);
    if (event.key === "ArrowDown" || (event.ctrlKey && event.key === "n")) palette.at = (palette.at + 1) % Math.max(1, picks.length);
    else if (event.key === "ArrowUp" || (event.ctrlKey && event.key === "p")) palette.at = (palette.at - 1 + picks.length) % Math.max(1, picks.length);
    else if (event.key === "Enter" && !event.isComposing) {
      event.preventDefault?.();
      if (picks[palette.at]) runPalette(picks[palette.at]);
      return;
    } else return;
    event.preventDefault?.();
    drawPaletteRows(list);
  });
  const foot = text("div", "palette-foot");
  for (const [keys, what] of [["↑↓", "to move"], ["↵", "to open"], ["esc", "to close"]]) {
    foot.append(text("kbd", null, keys), text("span", null, t(what)));
  }
  host.append(box, list, foot);
  drawPaletteRows(list);
  box.focus?.();
}

// Shortcuts -------------------------------------------------------------------
// Every key the window answers to, in one list: a key nobody can find is a key nobody uses.
const SHORTCUTS = [
  ["Everywhere", [
    ["K", "Search conversations, files and commands"],
    ["/", "Keyboard shortcuts"],
    [",", "Settings"],
    ["N", "New thread"],
  ]],
  ["In a conversation", [
    ["↵", "Send the message"],
    ["P", "Find a file"],
    ["T", "New tab"],
    ["W", "Close the tab"],
    ["1 … 9", "Go to a tab"],
    ["\\", "Split or join the view"],
    ["Ctrl+Tab", "Next tab", true],
    ["Esc", "Stop the agent, when the message box is empty", true],
    ["↑", "Take back the last message, in an empty message box", true],
    ["@", "Mention a member or a file", true],
    ["/", "Commands, at the start of a message", true],
  ]],
  ["In a file", [
    ["S", "Save"],
    ["F", "Find in the file"],
    ["L", "Address bar, in a browser tab"],
  ]],
];

function drawShortcuts(host) {
  for (const [group, keys] of SHORTCUTS) {
    host.append(text("h3", "shortcut-group", t(group)));
    const table = text("div", "shortcut-list");
    for (const [key, what, bare] of keys) {
      if (PEER && ["Settings", "Save", "Address bar, in a browser tab"].includes(what)) continue;
      const row = text("div", "shortcut");
      row.append(text("span", "what", t(what)), text("kbd", null, bare ? key : `${MOD}${key}`));
      table.append(row);
    }
    host.append(table);
  }
}

function openShortcuts() {
  state.panel = "shortcuts";
  el("panel").dataset.kind = "shortcuts";
  el("panel-title").textContent = t("Keyboard shortcuts");
  if (!el("panel").open) el("panel").showModal();
  el("panel-body").replaceChildren();
  drawShortcuts(el("panel-body"));
}

// Theme -----------------------------------------------------------------------
// Light or dark is the system's unless the person says otherwise; said here, it holds for this
// window on this machine.
function setTheme(theme) {
  remember("theme", theme);
  applyTheme();
}

function applyTheme() {
  const theme = ["light", "dark"].includes(remembered("theme")) ? remembered("theme") : null;
  const root = document.documentElement;
  if (!root) return;
  if (theme) root.setAttribute("data-theme", theme);
  else root.removeAttribute("data-theme");
  const size = Number(remembered("text-size"));
  if (size >= 11 && size <= 18) root.style.setProperty("--text-size", `${size}px`);
  else root.style.removeProperty("--text-size");
  // A terminal already drawn took its colours when it opened.
  for (const shell of shells.values()) shell.term?.options && (shell.term.options.theme = termTheme());
}

document.addEventListener("keydown", (event) => {
  const mod = event.metaKey || event.ctrlKey;
  if (!mod || event.altKey) return;
  if (event.key === "k" && !event.shiftKey) {
    event.preventDefault?.();
    state.query = "";
    openPanel("search");
  } else if (event.key === "/" && !event.shiftKey) {
    event.preventDefault?.();
    if (state.panel === "shortcuts") closePanel();
    else openShortcuts();
  } else if (event.key === "," && !event.shiftKey) {
    event.preventDefault?.();
    openPanel("settings");
  } else if (event.key === "n" && !event.shiftKey && event.metaKey) {
    event.preventDefault?.();
    press(el("new-thread"));
  }
});

el("activity").addEventListener("click", (event) => {
  event.stopPropagation();
  openPanel("activity");
});

// Side pane -----------------------------------------------------------------
const integratedWorkspaceStates = new Set(["applied", "merged"]);

function developmentState(route) {
  if (route.prior) return [t("Handed over"), route.error_kind].filter(Boolean).join(" · ");
  if (route.workspace === "patch") return t("Saved patch");
  if (integratedWorkspaceStates.has(route.workspace)) return t("Merged changes");
  if (route.workspace === "open" && route.state === "done") return t("Workspace open");
  if (route.outcome === "success") return t("verified");
  if (route.outcome === "failure") return [t("failed"), route.error_kind].filter(Boolean).join(" · ");
  if (route.state === "cancelled") return t("Team stopped");
  if (route.state === "checking") return t("Checking work");
  if (route.outcome === "partial_success" && route.read_only && route.state === "done") return t("done");
  if (route.outcome === "partial_success") return t("Checks unavailable");
  return t(route.state);
}

function developmentRow(host, group, seatsById) {
  const heading = text("div", "development-head");
  const stateLabel = { completed: "Team finished", interrupted: "Team stopped" }[group.state] || group.state;
  heading.append(text("b", null, t(seatsById ? "Development team" : "Latest team turn")),
    text("span", null, `#${group.ordinal} · ${t(stateLabel)}`));
  host.append(heading);
  const active = group.routes.filter((r) => !r.prior);
  const writers = active.filter((r) => r.background && !r.read_only);
  if (writers.length) {
    const integrated = writers.filter((r) => integratedWorkspaceStates.has(r.workspace));
    host.append(text("div", "development-summary", [
      `${t("Team seats")} ${active.length}`, `${t("Implementation")} ${writers.length}`,
      `${t("Merged changes")} ${integrated.length}/${writers.length}`,
    ].join(" · ")));
  }
  for (const route of group.routes) {
    const seat = !route.prior && seatsById?.get(route.seat_id);
    const row = text("div", "seat development-route");
    row.dataset.state = route.prior ? "handed-over" : route.state;
    row.dataset.who = route.role;
    row.dataset.tone = tone(route.role);
    const who = text("div", "who");
    who.append(mark(route.role), text("span", "name", seatLabel(state.view?.thread, route.role, route.lead)));
    if (route.lead || route.read_only) who.append(text("span", "ro", t(route.lead ? "Lead seat" : "reads only")));
    who.append(text("span", "live", developmentState(route)));
    row.append(who);
    const model = [route.manager, route.org_role, route.agent, route.model, route.reasoning].filter(Boolean).join(" · ");
    if (model) row.append(text("div", "what", model));
    const proof = [`${t("Sent messages")} ${route.messages}`];
    if (route.checks) proof.push(`${t("Checks passed")} ${route.passed}/${route.checks}`);
    row.append(text("div", "what development-proof", proof.join("   ·   ")));
    if (seat && !integratedWorkspaceStates.has(route.workspace) && !["done", "failed", "cancelled"].includes(route.state)) {
      const doing = seat.peer_status || doingNow(seat);
      if (doing) row.append(text("div", "what doing", doing));
    }
    host.append(row);
  }
}

function drawTeam(thread, development) {
  const host = text("div");
  teamRows(host, thread, development);
  settleRows(el("roster"), host);
}
function teamRows(host, thread, development) {
  if (!thread.seats.length && !development?.routes?.length) {
    host.append(text("p", "empty", t("No one is seated yet.")));
    return;
  }
  // Who is in the room now: the seats of the turn in hand. Every earlier turn's seats are in
  // the store too, and listing them all showed one agent three times for having sat three
  // times.
  const latest = thread.seats[thread.seats.length - 1]?.turn;
  const group = development?.routes?.length ? development : null;
  const current = group && group.turn === latest;
  const seats = thread.seats.filter((s) => s.turn === latest);
  const represented = new Set(current ? group.routes.filter((r) => !r.prior).map((r) => r.seat_id) : []);
  if (current) {
    const seatsById = new Map(seats.filter((seat) => seat.seat_id).map((seat) => [seat.seat_id, seat]));
    developmentRow(host, group, seatsById);
  }
  for (const seat of seats) {
    if (seat.seat_id && represented.has(seat.seat_id)) continue;
    const node = text("div", "seat");
    node.dataset.state = seat.state;
    node.dataset.who = seat.role;
    node.dataset.tone = tone(seat.role);
    const who = text("div", "who");
    who.append(mark(seat.role));
    who.append(text("span", "name", seatLabel(thread.thread, seat.role, seat.lead)));
    if (seat.read_only) who.append(text("span", "ro", t("reads only")));
    node.append(who);
    node.append(text("div", "what", [seat.agent, seat.model, seat.reasoning].filter(Boolean).join(" · ")));
    if (seat.peer_status) node.append(text("div", "what doing", seat.peer_status));
    else if (seat.doing) node.append(text("div", "what doing", seat.doing.split("\n")[0]));
    host.append(node);
  }
  if (group && !current) developmentRow(host, group);
  drawOrg(host);
}

// The organization below the lead: each member under the lead that hired it, to any depth. Drawn
// only where someone was hired in a role or by another lead, so a flat team looks as it did.
function drawOrg(host) {
  const members = (state.members || []).filter((m) => !m.left);
  if (!members.some((m) => m.manager || m.org_role)) return;
  host.append(text("p", "org-title", t("Organization")));
  const walk = (manager, depth) => {
    for (const m of members.filter((x) => (x.manager || null) === manager)) {
      const row = text("div", "orgmember");
      row.dataset.live = String(Boolean(m.live));
      row.dataset.depth = String(depth);
      row.style.paddingLeft = `${depth * 14}px`;
      row.append(text("span", "name", labelIn(state.view?.thread, m.name, null, m.display_name)));
      if (m.org_role) row.append(text("span", "ro", t(m.org_role)));
      const what = [m.title, m.live ? "" : m.state].filter(Boolean).join(" · ");
      if (what) row.append(text("span", "what", what));
      host.append(row);
      if (depth < 16) walk(m.name, depth + 1);
    }
  };
  walk(null, 0);
}

/// One changed file: its name and counts, its patch folded under it, and what can be done
/// with it in this scope.
function changeRow(host, thread, file, { scope, acts = [], mark = null }) {
  const row = text("div", "file");
  row.dataset.path = file.path;
  const cut = file.path.lastIndexOf("/");
  const name = text("span", "name");
  name.append(text("span", "base", file.path.slice(cut + 1)));
  if (cut > 0) name.append(text("span", "dir", file.path.slice(0, cut)));
  name.title = file.path;
  row.append(name);
  const tools = text("span", "file-acts");
  for (const [icon, label, run] of acts) {
    const button = action("", run, "file-act");
    button.append(drawn(icon));
    button.title = t(label);
    button.setAttribute("aria-label", `${t(label)} ${file.path}`);
    tools.append(button);
  }
  row.append(tools);
  if (file.added !== undefined) {
    const stat = text("span", "stat");
    stat.append(text("span", "add", `+${file.added}`));
    stat.append(document.createTextNode(" "));
    stat.append(text("span", "del", `−${file.removed}`));
    row.append(stat);
  }
  if (mark) {
    const letter = text("span", "badge", mark);
    letter.dataset.mark = mark;
    row.append(letter);
  }
  row.append(action(t("Open file"), () => showFiles(file.path), "open"));
  menuOn(row, () => fileMenu(thread.thread.id, file.path, { open: () => showFiles(file.path) }));
  host.append(row);

  const diff = text("pre", "diff");
  diff.hidden = true;
  host.append(diff);
  row.addEventListener("click", async () => {
    diff.hidden = !diff.hidden;
    if (diff.hidden || diff.childElementCount) return;
    const patch =
      scope === "turn"
        ? await call("patch", { id: file.latest_patch })
        : await call("tree_patch", { thread: thread.thread.id, scope, path: file.path });
    diff.replaceChildren();
    if (!patch && mark === "U") {
      diff.append(text("span", "h", `${t("A new file; nothing to compare it with.")}\n`));
      return;
    }
    let line = 0;
    for (const row of (patch || "").split("\n")) {
      const header = row.startsWith("@") || row.startsWith("+++") || row.startsWith("---") || row.startsWith("diff ") || row.startsWith("index ");
      const kind = header ? "h" : row.startsWith("+") ? "i" : row.startsWith("-") ? "d" : null;
      if (!header) line += 1;
      const node = text("span", kind, row + "\n");
      const at = line;
      // Clicking a line is how a comment is left, which is how the next message is written.
      node.addEventListener("click", () => {
        if (header) return;
        askNote(node, `${file.path}:${at}`, (note) => {
          state.comments.push([file.path, at, note]);
          drawReview();
        });
      });
      diff.append(node);
    }
  });
}

async function drawChanges(thread) {
  const host = el("files");
  const id = thread.thread.id;
  // "Last turn" is what the agent said it changed, which is all that survives the tree moving
  // on. The git scopes are what is actually there now, and they are the authority.
  if (state.scope === "unstaged") {
    const [files, staged, scm] = await Promise.all([
      call("tree_files", { thread: id, scope: "unstaged" }),
      quietly("tree_files", { thread: id, scope: "staged" }),
      quietly("scm_changes", { thread: id }),
    ]);
    host.replaceChildren();
    if (scm) return drawWorkingTree(host, thread, scm, files || [], staged || []);
    if (!(files || []).length) host.append(text("p", "empty", t("Nothing in this scope.")));
    for (const file of files || []) changeRow(host, thread, file, { scope: "unstaged" });
    return;
  }
  const files =
    state.scope === "turn"
      ? thread.files
      : (await call("tree_files", { thread: id, scope: state.scope })) || [];
  if (state.scope === "turn" && files.length) {
    // What a turn said it changed does not change under it: a patch being read stays open.
    redraw(host, id, () => arrange(host, files.flatMap((file) => drawnFrom(`file\n${file.turn}\n${file.path}`, file, () => {
      const rows = [];
      changeRow({ append: (...nodes) => rows.push(...nodes) }, thread, file, { scope: "turn" });
      return rows;
    }))));
    return;
  }
  host.replaceChildren();
  if (!files.length) {
    host.append(
      text("p", "empty", t(state.scope === "turn" ? "Nothing changed in this conversation yet." : "Nothing in this scope.")),
    );
    return;
  }
  for (const file of files) changeRow(host, thread, file, { scope: state.scope });
}

// Source control: what is staged and what is not, each file moved between the two or put back,
// a message, and Commit. Every button is a git command the person pressed (`scm.rs`); none of it
// is the agents'. The message being written is kept per folder while the pane is redrawn.
const commitDrafts = new Map();
const scmBusy = { on: false };
async function drawWorkingTree(host, thread, [sync, changes], unstagedStats, stagedStats) {
  const id = thread.thread.id;
  const again = async () => {
    const fresh = await readThread(id);
    if (fresh && state.thread === id && state.scope === "unstaged") await drawChanges(fresh);
    if (state.tree?.thread === id) drawFiles(true);
  };
  const run = async (name, args = {}, done = null) => {
    if (scmBusy.on) return;
    scmBusy.on = true;
    host.dataset.busy = "true";
    const answer = await invoke(name, { thread: id, ...args }).then((value) => ({ value }), (error) => ({ error: String(error) }));
    scmBusy.on = false;
    host.dataset.busy = "false";
    if (answer.error) report(answer.error);
    else done?.(answer.value);
    await again();
  };
  const stats = (rows) => new Map(rows.map((row) => [row.path, row]));
  const [staged, unstaged] = [stats(stagedStats), stats(unstagedStats)];
  const letters = { "?": "U", A: "A", M: "M", D: "D", R: "R", C: "A", U: "!", T: "M" };
  const inIndex = changes.filter((c) => c.staged);
  const inTree = changes.filter((c) => c.unstaged);

  const box = text("form", "commit-box");
  const message = document.createElement("textarea");
  message.rows = 2;
  message.id = "commit-message";
  message.setAttribute("placeholder", t("Commit message"));
  message.setAttribute("aria-label", t("Commit message"));
  message.value = commitDrafts.get(id) || "";
  message.addEventListener("input", () => {
    commitDrafts.set(id, message.value);
    sizeBox(message);
  });
  const commit = text("button", "primary", inIndex.length || !inTree.length ? t("Commit") : t("Commit all"));
  commit.type = "submit";
  commit.disabled = !changes.length;
  commit.title = `${MOD}↵`;
  // The branch is a button: the others to switch to, and a new one from here.
  const where = text("button", "branch-line");
  where.type = "button";
  where.title = t("Switch branch");
  where.append(drawn("git-branch"), text("span", "branch", sync.branch || "—"));
  where.addEventListener("click", async (event) => {
    event.stopPropagation();
    const names = (await quietly("scm_branches", { thread: id })) || [];
    openMenu(event, [
      ...names.slice(0, 20).map((name) => ({
        key: `branch:${name}`, label: name, icon: "git-branch", on: name === sync.branch, run: () => run("scm_switch", { branch: name, create: false }),
      })),
      ...(names.length ? ["sep"] : []),
      { key: "new-branch", label: "New branch…", icon: "plus", run: async () => {
        const name = await askName({ title: t("New branch"), value: "", verb: t("Create") });
        if (name) run("scm_switch", { branch: name, create: true });
      } },
    ]);
  });
  if (sync.ahead) where.append(text("span", "ahead", `${sync.ahead} ${t("to push")}`));
  if (sync.behind) where.append(text("span", "behind", `${sync.behind} ${t("to pull")}`));
  const row = text("div", "commit-row");
  row.append(where);
  if (sync.behind) row.append(action(t("Pull"), () => run("scm_pull", {}, () => report(t("Pulled.")))));
  if (sync.remote && (sync.ahead || !sync.upstream)) {
    row.append(action(t(sync.upstream ? "Push" : "Publish branch"), () => run("scm_push", {}, () => report(t("Pushed.")))));
  }
  if (sync.remote) {
    row.append(action(t("Pull request…"), () => askPullRequest(id, run)));
  }
  row.append(commit);
  box.append(message, row);
  const submit = () => {
    const words = message.value.trim();
    if (!words) {
      message.focus?.();
      report(t("A commit needs a message."));
      return;
    }
    run("scm_commit", { message: words, all: !inIndex.length }, (done) => {
      commitDrafts.delete(id);
      report(`${t("Committed")} ${done.hash} — ${done.subject}`);
    });
  };
  box.addEventListener("submit", (event) => {
    event.preventDefault();
    submit();
  });
  message.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
      event.preventDefault();
      submit();
    }
  });
  host.append(box);
  sizeBox(message);

  if (!changes.length) {
    host.append(text("p", "empty", t("Nothing to commit: the folder is as the last commit left it.")));
    return;
  }
  const section = (title, count, act) => {
    const head = text("div", "scm-head");
    head.append(text("span", "title", title), text("span", "count", String(count)));
    if (act) {
      const all = action(t(act[0]), act[1], "scm-all");
      head.append(all);
    }
    host.append(head);
  };
  if (inIndex.length) {
    section(t("Staged"), inIndex.length, ["Unstage all", () => run("scm_unstage", { paths: [] })]);
    for (const change of inIndex) {
      changeRow(host, thread, { path: change.path, ...(staged.get(change.path) || {}) }, {
        scope: "staged",
        mark: letters[change.staged] || change.staged,
        acts: [["arrow-left", "Unstage", () => run("scm_unstage", { paths: [change.path] })]],
      });
    }
  }
  if (inTree.length) {
    section(t("Changes"), inTree.length, ["Stage all", () => run("scm_stage", { paths: [] })]);
    for (const change of inTree) {
      const fresh = change.unstaged === "?";
      changeRow(host, thread, { path: change.path, ...(unstaged.get(change.path) || {}) }, {
        scope: "unstaged",
        mark: letters[change.unstaged] || change.unstaged,
        acts: [
          ["trash", fresh ? "Delete" : "Discard changes", async () => {
            const sure = await ask({
              title: t(fresh ? "Delete this file?" : "Discard the changes?"),
              body: `${change.path} — ${t(fresh ? "It was never committed, so it cannot be brought back." : "The file goes back to what was last staged or committed. This cannot be undone.")}`,
              verb: t(fresh ? "Delete" : "Discard"),
            });
            if (sure) run("scm_discard", { paths: [change.path] });
          }],
          ["plus", "Stage", () => run("scm_stage", { paths: [change.path] })],
        ],
      });
    }
  }
}

/// A pull request for the branch, opened through `gh` as the person: a title and what it is
/// about, or both left empty for git's own (the commits).
function askPullRequest(thread, run) {
  const host = el("files");
  for (const open of host.querySelectorAll(".pr-form")) open.remove();
  const form = text("form", "pr-form note-form");
  const title = document.createElement("input");
  title.type = "text";
  title.setAttribute("placeholder", t("Title (empty: taken from the commits)"));
  const body = document.createElement("textarea");
  body.rows = 3;
  body.setAttribute("placeholder", t("What this changes and why"));
  const draft = document.createElement("input");
  draft.type = "checkbox";
  const label = text("label", "note-hint");
  label.append(draft, document.createTextNode(` ${t("Draft")}`));
  const row = text("div", "note-row");
  const go = text("button", "primary", t("Create pull request"));
  go.type = "submit";
  row.append(label, action(t("Cancel"), () => form.remove()), go);
  form.append(title, body, text("p", "note-hint", t("Pushes the branch and opens the pull request on GitHub as you. It is public where the repository is.")), row);
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    const args = { title: title.value, body: body.value, draft: Boolean(draft.checked) };
    form.remove();
    run("scm_pull_request", args, (url) => {
      report(`${t("Pull request opened")}: ${url}`);
      if (/^https:\/\//.test(url)) openWebLink(url);
    });
  });
  host.querySelectorAll(".commit-box")[0]?.after(form);
  title.focus?.();
}

/// The comments waiting to be sent. They are not a review mechanism of their own: they become
/// one message, routed like any other, continuing the same conversation.
function drawReview() {
  const form = el("review-form");
  const list = el("review-list");
  list.replaceChildren();
  form.hidden = state.comments.length === 0;
  state.comments.forEach(([path, line, note], index) => {
    const row = text("div", "comment");
    row.append(text("span", "at", `${path}:${line} `));
    row.append(text("span", null, note));
    const drop = document.createElement("button");
    drop.type = "button";
    drop.textContent = "×";
    drop.addEventListener("click", () => {
      state.comments.splice(index, 1);
      drawReview();
    });
    row.append(drop);
    list.append(row);
  });
}

el("review-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  if (!state.comments.length || !state.thread) return;
  const comments = state.comments;
  state.comments = [];
  drawReview();
  await call("comment", { thread: state.thread, comments });
  await call("ensure_host", { thread: state.thread });
  await refresh(true);
});

for (const button of document.querySelectorAll(".scope")) {
  button.addEventListener("click", async () => {
    state.scope = button.dataset.scope;
    for (const other of document.querySelectorAll(".scope")) {
      other.setAttribute("aria-selected", String(other === button));
    }
    const thread = await readThread(state.thread);
    if (thread) await drawChanges(thread);
  });
}

// The channel ---------------------------------------------------------------
// A conversation reads as a team channel (docs/team-channel-design.md): the body holds the
// person's messages, the lead's replies, one assignment per member with a bar under it, and
// what members posted to everyone. What a member and the lead say about the work is a reply in
// that member's thread, which opens in the side pane in place of the tabs until it is closed.
const lowered = (value) => String(value ?? "").toLowerCase();

/// The lead as the channel names it: by its role, with the route it last ran on.
function leadOf(thread) {
  // Whoever leads now (the phone's `leadNow`): a conversation that changed agents has a lead
  // row for each, and the first is whoever led it first.
  const leads = (thread.thread.agents || []).filter((a) => a.lead);
  const ledAt = (a) => a.led_at ?? a.last_at ?? 0;
  const row = leads.find((a) => (a.led_live ?? a.live) > 0)
    || leads.reduce((best, a) => (best && ledAt(best) >= ledAt(a) ? best : a), null) || {};
  const seat = (thread.seats || []).find((s) => s.lead);
  return {
    name: "lead",
    agent: row.agent || seat?.agent || thread.thread.agent || null,
    provider: row.provider || thread.thread.provider || null,
    model: row.model || seat?.model || "",
  };
}

const memberOf = (name) => (state.members || []).find((m) => lowered(m.name) === lowered(name));
function memberLabel(name) {
  const member = memberOf(name);
  return labelIn(state.view?.thread, name, member?.org_role, member?.display_name);
}

/// The short name Orochi (or the person) gave the agent known as `key` in a conversation.
const givenIn = (thread, key) => thread?.names?.[lowered(key)] || "";
/// Its role in words: the key, and the role it was hired in where that says something else.
const roleLabel = (key, org) =>
  org && lowered(org) !== lowered(key) ? `${t(key)} (${t(org)})` : t(key || "");
/// The same from a row that knows only a seat's role: a turn's lead seat is named for its work,
/// and is the lead doing it.
function seatLabel(thread, role, lead) {
  const rows = members(thread || {}).filter((m) => lowered(m.role) === lowered(role));
  const leads = lead ?? (lowered(role) === "lead" || rows.some((m) => m.lead && !m.beside));
  if (!leads) return labelIn(thread, role, rows.find((m) => m.org_role)?.org_role);
  return [labelIn(thread, "lead"), duty(role)].filter(Boolean).join(" · ");
}
const threadRow = (id) => state.projects.flatMap((p) => p.threads).find((th) => th.id === id);
/// A name never stands without the role it goes with.
const labelIn = (thread, key, org, given = givenIn(thread, key)) =>
  [given, roleLabel(key, org)].filter(Boolean).join(" · ");

/// What waits on the person, in a few words.
const NEEDS = {
  asking: "asking you",
  mention: "mentioned you",
  worktree: "worktree open",
  trial: "trial not applied",
};

/// Where a member stands, as its bar says it: working with what it is doing, asking, reported,
/// what became of its worktree, stopped or failed.
function memberState(m) {
  if (!m) return { tone: "muted", label: t("done") };
  if (needsLogin(m)) return { tone: "ask", label: t("Needs sign-in") };
  const working = m.live || ["working", "choosing", "starting"].includes(m.state);
  if (m.state === "asking") return { tone: "ask", label: t("asking") };
  if (working) {
    const doing = doingNow(m);
    if (m.doing === WAITS) return { tone: "live", label: doing };
    return { tone: "live", label: doing ? `${t("working")} — ${doing}` : t("working") };
  }
  if (m.state === "failed") return { tone: "danger", label: t("failed") };
  if (["interrupted", "cancelled", "stopped"].includes(m.state)) return { tone: "warn", label: t("stopped") };
  const ws = m.workspace_state;
  if (ws === "applied" || ws === "merged") return { tone: "ok", label: t("applied") };
  if (ws === "patch") return { tone: "warn", label: t("patch kept") };
  if (ws === "pr") return { tone: "ok", label: t("pull request") };
  if (m.trial_state === "clean" && ws === "open") return { tone: "ask", label: t("trial clean") };
  if (m.reported) return { tone: "muted", label: t("reported") };
  return { tone: "muted", label: t("done") };
}

/// "reviewer is replying…": a member answering the person directly, while it works. Its face
/// and name as its answer will carry them, and a quiet way to stop it.
function replying(seat, live, thread, what = t("is replying…")) {
  const row = text("div", "replying");
  const name = seat.member || seat.role;
  row.append(person({ role: name, agent: live.agent, provider: live.provider, model: live.model }));
  row.append(text("span", "name", memberLabel(name)));
  row.append(text("span", "what", what));
  const stop = text("button", "link", t("Stop"));
  stop.type = "button";
  stop.addEventListener("click", () => call("stop_seat", { thread: thread.thread.id, seat: live.seat_id }));
  row.append(stop);
  return row;
}

/// The bar under a member's assignment: who spoke in its thread, how many replies, when the
/// last one came and where the member stands. Marked where something waits on the person.
function threadBar(thread, name, said = state.said || [], work = null) {
  const key = lowered(name);
  const m = memberOf(name);
  const rows = said.filter((l) => l.kind === "message" && lowered(l.member) === key && l.via !== "handoff");
  const asides = asidesTo(thread, name);
  const replies = (m ? m.replies : rows.length) + asides.length;
  const last = Math.max(m?.last_reply_at ? m.last_reply_at * 1000 : rows.at(-1)?.at ?? 0, asides.at(-1)?.at ?? 0) || null;
  const faces = rows.map((row) => [row.role || row.who, row.agent, row.provider, row.model]);
  const live = work?.live;
  const manager = m?.manager || "lead";
  const owner = live && memberLabel(manager);
  const progress = work?.seat?.peer_status || doingNow(live) || doingNow(work?.seat);
  const id = thread.thread.id;
  return drawnFrom(`bar\n${key}`, [id, name, m, needsLogin(m), faces, replies, last && since(last),
    live?.seat_id, live?.title, work?.seat?.title, live?.state, live?.agent, live?.model, live?.provider, owner, progress, live && since(live.started_at)], () => {
    if (!live) return makeThreadBar(name, m, rows, replies, last);
    const current = { ...m, name, agent: live.agent || m?.agent, provider: live.provider || m?.provider, model: live.model || m?.model,
      live: true, state: live.state, doing: null };
    const row = text("div", "member-work");
    const link = makeThreadBar(name, current, rows, replies, last);
    link.append(text("span", "owner", t("Assigned by {name}").replace("{name}", owner)));
    const title = live.title || work.seat?.title || m?.title;
    if (title) link.append(text("span", "assignment", title));
    if (progress && progress !== title) link.append(text("span", "progress", progress));
    const stop = text("button", "link", t("Stop"));
    stop.type = "button";
    stop.title = memberLabel(name);
    stop.setAttribute("aria-label", `${t("Stop")} · ${stop.title}`);
    stop.addEventListener("click", () => call("stop_seat", { thread: id, seat: live.seat_id }));
    row.append(link, text("span", "elapsed", since(live.started_at)), stop);
    return row;
  });
}
function makeThreadBar(name, m, rows, replies, last) {
  const node = text("button", "thread-bar");
  node.type = "button";
  node.dataset.member = name;
  if (m?.needs || needsLogin(m)) node.dataset.needs = m?.needs || "login";
  const faces = text("span", "stack");
  faces.append(person({ role: name, agent: m?.agent, provider: m?.provider, model: m?.model }));
  const seen = new Set([`${m?.agent}/${m?.provider}`]);
  for (const row of rows) {
    const id = `${row.agent}/${row.provider}`;
    if (!row.agent || seen.has(id)) continue;
    seen.add(id);
    faces.append(person({ role: row.role || row.who || name, agent: row.agent, provider: row.provider, model: row.model }));
  }
  node.append(faces);
  node.append(text("span", "name", memberLabel(name)));
  if (replies || !needsLogin(m)) node.append(text("span", "replies", `${replies} ${t(replies === 1 ? "reply" : "replies")}`));
  if (last) node.append(text("span", "last", `${t("last reply")} ${since(last)}`));
  const status = memberState(m);
  const pill = text("span", "pill", status.label);
  pill.dataset.tone = status.tone;
  pill.title = status.label;
  node.append(pill);
  if (m?.needs) node.append(text("span", "needs", t(NEEDS[m.needs] || m.needs)));
  node.addEventListener("click", () => showMember(name));
  return node;
}

/// What the lead said to members as it worked, by `seq`: a paragraph beginning with `@name` is a
/// reply in that member's thread (`to`), and what is left of the message is the channel's
/// (`rest`). A turn that has ended on nothing but such a reply keeps it in the channel as well,
/// so its last words are never out of sight.
function asidesOf(thread) {
  const names = new Map();
  for (const s of thread.seats) if (s.member) names.set(lowered(s.member), lowered(s.member));
  for (const m of state.members || []) {
    for (const n of [m.name, m.display_name]) if (n) names.set(lowered(n), lowered(m.name));
  }
  const running = thread.running_turn === undefined
    ? (thread.thread.status === "working" ? thread.items.at(-1)?.turn : null)
    : thread.running_turn;
  const asides = new Map();
  const last = new Map();
  for (const item of thread.items) {
    if (item.kind !== "agent_message" || item.member || item.lane > 0 || item.failed || !item.text?.trim()) continue;
    last.set(item.turn, item);
    const to = [];
    const rest = [];
    let fenced = false;
    for (const part of item.text.split(/\n[ \t]*\n/)) {
      const opening = fenced ? "" : part.match(/^\s*(?:@[^\s@,:、：]+[\s,:、：]*)+/)?.[0] || "";
      const whom = [...opening.matchAll(/@([^\s@,:、：]+)/g)].map((x) => names.get(lowered(x[1]))).filter(Boolean);
      if ((part.match(/^\s*```/gm) || []).length % 2) fenced = !fenced;
      if (whom.length) to.push({ whom, text: part.trim() });
      else rest.push(part);
    }
    if (to.length) asides.set(item.seq, { to, rest: withoutStatus(rest.join("\n\n")).trim() });
  }
  for (const [turn, item] of last) {
    const aside = asides.get(item.seq);
    if (aside && !aside.rest && turn !== running) aside.rest = item.text;
  }
  return asides;
}

/// The same, as the replies `name`'s thread draws.
function asidesTo(thread, name) {
  const asides = asidesOf(thread);
  return thread.items.flatMap((i) => (asides.get(i.seq)?.to || [])
    .filter((a) => a.whom.includes(lowered(name)))
    .map((a) => ({ ...i, kind: "message", who: "lead", role: null, via: "lead", mentions: a.whom, text: withoutStatus(a.text) })));
}

/// The last words of each finished helper: its report. One the person was speaking to directly
/// has answered already, and a look at the running work ends with a verdict for the lead.
function reportsOf(thread) {
  const seats = new Map(thread.seats
    .filter((s) => s.background && s.member && s.state === "done" && !String(s.origin || "").startsWith("user-"))
    .map((s) => [s.seat_id, s]));
  const last = new Map();
  for (const item of thread.items) {
    if (item.kind === "agent_message" && item.member && !item.failed && item.text?.trim() && seats.has(item.seat_id)) last.set(item.seat_id, item);
  }
  return new Set([...last.values()].filter((item) => !/^\W*CHECK:/m.test(item.text)));
}

/// A reply without its closing `STATUS: done`, which is for Orochi and not for the person.
/// What a member wrote down for its role at the end of a reply is Orochi's to keep, not said.
function withoutLearning(words) {
  const said = words.replace(/<(lesson|skill|followed|team|need)\b[^>]*>[\s\S]*?(<\/\1>|$)/g, "");
  return said === words ? words : said.trimEnd();
}
/// Orochi Brain answers a team that asked it as JSON, which is for Orochi: the person reads
/// what it said, and what it wants to ask them, as words.
function answered(words) {
  const whole = words.trim().replace(/^```(?:json)?\s*([\s\S]*?)\s*```$/, "$1");
  if (!whole.startsWith("{") || !whole.endsWith("}")) return words;
  let answer;
  try {
    answer = JSON.parse(whole);
  } catch {
    return words;
  }
  if (!answer || !["continue", "ask", "wait", "done"].includes(answer.action)) return words;
  const said = [answer.say, answer.ask].filter((part) => typeof part === "string" && part.trim()).map((part) => part.trim());
  return said.length ? said.join("\n\n") : words;
}
function withoutStatus(words) {
  return withoutLearning(answered(words)).replace(/(^|\n)\s*[`*_]*STATUS:[`*_]*\s*(done|completed?|finished|blocked|wait(ing)?\b[^\n]*)[`*_.]*\s*$/i, "");
}

/// A report short enough for the channel, cut between paragraphs; the whole is in the thread.
function brief(words, limit = 700) {
  const whole = words.trim();
  if (whole.length <= limit) return whole;
  const cut = whole.lastIndexOf("\n\n", limit);
  const kept = whole.slice(0, cut > limit / 3 ? cut : limit).trimEnd();
  // A fence left open would swallow what follows it.
  return `${kept}${(kept.match(/^```/gm) || []).length % 2 ? "\n```" : ""}\n\n…`;
}

/// What a completion turn is, in one line: whose reports it carries, each a way into that
/// member's thread. The turn's text is Orochi's own, so it is never drawn as a post.
function reportsLine(origin, body, thread, said) {
  const line = text("div", "reports-line");
  const names = new Map();
  for (const m of state.members || []) names.set(lowered(m.name), m.name);
  for (const l of said) if (l.via === "handoff" && l.member) names.set(lowered(l.member), l.member);
  const named_ = [...names.entries()]
    .filter(([key]) => new RegExp(`(^|[^\\w])${key.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}($|[^\\w])`, "i").test(body || ""))
    .map(([, name]) => name);
  const head = origin === "merge" ? t("from the merge") : origin === "mail" ? t("from a message") : t("reports from");
  line.append(text("span", "lead-in", head));
  if (!named_.length && origin === "background") line.append(text("span", null, ` ${t("the helpers")}`));
  named_.forEach((name, index) => {
    line.append(text("span", null, index ? ", " : " "));
    const link = text("button", "link", memberLabel(name));
    link.type = "button";
    link.addEventListener("click", () => showMember(name));
    line.append(link);
  });
  return line;
}

/// The thread panel ----------------------------------------------------------
const threadDrafts = new Map();
function selectReplyTarget(next) {
  const box = el("member-reply");
  if (state.replyDraft && box.value) threadDrafts.set(state.replyDraft, box.value);
  else threadDrafts.delete(state.replyDraft);
  state.replyDraft = next && JSON.stringify([state.thread, next]);
  drawOutgoing(replyFiles());
  box.value = threadDrafts.get(state.replyDraft) || "";
  box.style.height = "auto";
  el("member-also-box").checked = false;
}
function showMessage(voice) {
  selectReplyTarget(voice.root);
  state.replyParent = voice;
  state.member = voice.mine ? "lead" : voice.who;
  el("member-col").hidden = false;
  el("member-also").hidden = true;
  el("threads-menu").hidden = true;
  el("threads-ctl").setAttribute("aria-expanded", "false");
  if (state.view) void drawMember(state.view);
  el("member-reply").focus?.();
}

function drawMessageReplies(thread, parent) {
  const host = el("member-body");
  const opened = state.memberThread !== state.replyDraft;
  state.memberThread = state.replyDraft;
  const stick = opened || host.scrollTop + host.clientHeight >= host.scrollHeight - 40;
  const rows = [...thread.items.filter((i) => i.reply_root === parent.root && (["user_message", "agent_message"].includes(i.kind) || (i.kind === "note" && i.status === "failed"))),
    ...(state.said || []).filter((i) => i.reply_root === parent.root)];
  rows.sort((a,b) => a.at - b.at || a.seq - b.seq);
  el("member-title").replaceChildren(text("span", "name", t("Reply in thread")), text("span", "route-name", memberLabel(state.member)));
  redraw(host, conversationBasis(thread), () => {
    const page = new Frame(host);
    page.append(keptPost("parent", {...parent, root: null, openMember: null}, false));
    page.append(text("div", "thread-divider", `${rows.length} ${t(rows.length === 1 ? "reply" : "replies")}`));
    for (const row of rows) {
      const mine = row.via === "user" || row.kind === "user_message";
      page.append(keptPost(`${row.kind}:${row.seq}`, {
        who: mine ? "you" : row.member || "lead", mine, text: row.text, at: row.at,
        agent: row.agent, provider: row.provider, model: row.model,
      }, false));
    }
    page.settle();
  }, opened);
  follow(host, stick);
}

async function showMember(name) {
  selectReplyTarget(`member:${name}`);
  state.replyParent = null;
  el("member-also").hidden = false;
  state.member = name;
  // One thread column at a time, beside the body; the side pane is not touched.
  el("member-col").hidden = false;
  el("threads-menu").hidden = true;
  el("threads-ctl").setAttribute("aria-expanded", "false");
  if (state.view) await drawMember(state.view);
}

function closeMember() {
  if (!state.member) return;
  selectReplyTarget(null);
  state.replyParent = null;
  state.member = null;
  el("member-col").hidden = true;
  closeMentions();
}
el("member-close").addEventListener("click", closeMember);

async function drawMember(thread, snapshot) {
  // A thread is made of what was said in it anywhere in the conversation.
  if (heldThreads.get(thread.thread.id)?.from != null) {
    const id = thread.thread.id;
    await showEarlier(id, null);
    if (state.thread !== id) return;
    thread = heldThreads.get(id)?.thread ?? thread;
  }
  if (state.replyParent) return drawMessageReplies(thread, state.replyParent);
  const name = state.member;
  const selected = state.thread;
  if (!name) return;
  const key = lowered(name);
  const mine = (row) => lowered(row.member) === key;
  const m = memberOf(name);
  const head = el("member-title");
  head.replaceChildren();
  redraw(head, "", () => head.append(face(m?.agent, m?.provider, m?.model)));
  const label = text("span", "name", memberLabel(name));
  label.title = label.textContent;
  head.append(label);
  if (m) {
    const rename = text("button", "member-rename");
    rename.type = "button";
    rename.title = t("Rename");
    rename.setAttribute("aria-label", rename.title);
    rename.append(drawn("pencil"));
    rename.addEventListener("click", async () => {
      const next = await askName({ title: t("Member name for @mentions"), value: m.display_name ?? m.name, verb: t("Rename") });
      if (next === null) return;
      await call("rename_member", { thread: thread.thread.id, member: m.name, name: next });
      await refresh(true);
    });
    head.append(rename);
  }
  const route = [m?.agent, m?.model].filter(Boolean).join(" · ");
  if (route) head.append(text("span", "route-name", route));
  const status = memberState(m);
  const pill = text("span", "pill", status.label);
  pill.dataset.tone = status.tone;
  head.append(pill);

  const said = (state.said || []).filter((l) => l.kind === "message");
  const team = snapshot || (await call("team", { thread: thread.thread.id })) || {};
  // Another thread may have been opened, or this one closed, while the team was read.
  if (state.replyParent || state.member !== name || state.thread !== selected) return;
  const host = el("member-body");
  const opened = state.memberThread !== `${thread.thread.id}:${name}`;
  state.memberThread = `${thread.thread.id}:${name}`;
  const stick = opened || host.scrollTop + host.clientHeight >= host.scrollHeight - 40;
  redraw(host, conversationBasis(thread), () => drawMemberIn(host, thread, { name, key, mine, m, said, team, stick }), opened);
}

function drawMemberIn(host, thread, { name, key, mine, m, said, team, stick }) {
  const page = new Frame(host);

  const counts = replyCounts(thread, said);
  // No thread inside a thread: only replies written before are still reached from here.
  const target = (root) => counts.get(root) ? {root, count: counts.get(root)} : {};
  said = said.filter((row) => !row.reply_root);
  thread = {...thread, items: thread.items.filter((row) => !row.reply_root)};
  // The parent: what the lead asked of the member.
  const handoffs = said.filter((l) => l.via === "handoff" && mine(l));
  const parent = handoffs[0];
  const lead = leadOf(thread);
  const top = frame("parent", "thread-parent");
  if (parent) {
    top.append(keptPost("assignment", { ...target(`m:${parent.seq}`), who: named(parent), at: parent.at, text: parent.text, agent: parent.agent || lead.agent, provider: parent.provider || lead.provider, mentions: parent.mentions }, false));
  } else if (m?.title) {
    top.append(keptPost("assignment", { who: lead.name, text: `@${name} ${m.title}`, agent: lead.agent, provider: lead.provider }, false));
  }
  page.append(top);

  // The thread: replies and the member's seats' work in the order they happened.
  const lines = [
    ...said.filter((l) => mine(l) && l.via !== "handoff").map((l) => ({ ...l, k: "said" })),
    ...asidesTo(thread, name).map((l) => ({ ...l, k: "said" })),
    ...handoffs.slice(1).map((l) => ({ ...l, k: "again" })),
    ...thread.items.filter((i) => mine(i)).map((i) => ({ ...i, k: "item" })),
  ].sort((a, b) => (a.at ?? 0) - (b.at ?? 0) || (a.seq ?? 0) - (b.seq ?? 0));
  const items = lines.filter((l) => l.k === "item");
  const logins = collectLogins(items);
  const liveIds = new Set(state.live.filter((s) => s.thread_id === thread.thread.id).map((s) => s.seat_id));
  const lastMessage = new Set();
  // The last thing each seat said is its report: the one before the next seat begins.
  let finalMessage = true;
  for (let i = items.length - 1; i >= 0; i--) {
    const item = items[i];
    if (item.kind === "route") finalMessage = true;
    if (item.kind !== "agent_message") continue;
    if (finalMessage && !liveIds.has(item.seat_id)) lastMessage.add(item);
    finalMessage = false;
  }
  const body = frame("lines", "thread-lines");
  let folds = 0;
  const divider = (line, words) => drawnFrom(`divider\n${line.seq}`, words, () => text("div", "thread-divider", words));
  let pending = [];
  let routed = false;
  let voice = null;
  const flush = () => {
    if (pending.length) body.append(work(pending, `work\n${++folds}`));
    pending = [];
  };
  let againAt = -Infinity;
  for (const line of lines) {
    if (line.k === "again") {
      flush();
      body.append(divider(line, `${t("continued at")} ${hhmm(line.at)}`));
      body.append(keptPost(`again\n${line.seq}`, { ...target(`m:${line.seq}`), who: named(line), at: line.at, text: line.text, agent: line.agent || lead.agent, provider: line.provider || lead.provider, mentions: line.mentions }, false));
      againAt = line.at;
      voice = null;
      continue;
    }
    if (line.k === "said") {
      flush();
      const who = named(line);
      body.append(keptPost(`said\n${line.seq}`, { ...target(`${line.via === "lead" ? "i" : "m"}:${line.seq}`), who, at: line.at, text: line.text, mine: line.via === "user", agent: line.agent, provider: line.provider, model: line.model, mentions: line.mentions, reactions: line.reactions }, voice === who));
      voice = who;
      continue;
    }
    if (line.kind === "thought" || line.kind === "tool_call") {
      pending.push(line);
      continue;
    }
    flush();
    if (loginNote(line)) {
      if (logins.posts.has(line.seq)) {
        body.append(loginPost(thread, line, true));
        voice = null;
      }
    } else if (line.kind === "route") {
      // A later seat of the same member: the thread goes on where the earlier one stopped.
      if (routed && line.at - againAt > 120000) {
        const d = line.data || {};
        const where = [d.agent, d.model, d.reasoning].filter(Boolean).join(" · ");
        body.append(divider(line, `${t("continued at")} ${hhmm(line.at)}${where ? ` · ${where}` : ""}`));
        voice = null;
      }
      routed = true;
    } else if (line.kind === "agent_message") {
      const who = line.role || name;
      const said = { ...target(`i:${line.seq}`), who, at: line.at, text: line.text, agent: line.agent, provider: line.provider, model: line.model };
      const run = voice === who;
      const last = lastMessage.has(line);
      body.append(drawnFrom(`reply\n${line.seq}`, [said, run, last], () => {
        const node = post(said, run);
        if (last) {
          node.dataset.report = "true";
          node.append(text("div", "report-tag", t("report")));
        }
        return node;
      }));
      voice = who;
    } else if (line.kind === "checks") {
      body.append(drawnFrom(`checks\n${line.seq}`, line.data, () => checks(line)));
    } else if (line.kind === "media") {
      body.append(mediaFigure(line, thread.thread.id));
    } else if (line.kind === "surface" && line.data?.components) {
      body.append(keptSurface(line, false));
    }
  }
  flush();
  if (!lines.length) body.append(carried("empty", () => text("p", "empty", t("Nothing said in this thread yet."))));
  // Answering what the person wrote in this thread: said here, as in the channel.
  for (const live of (state.live || []).filter((l) => l.thread_id === thread.thread.id)) {
    const seat = thread.seats.find((s) => s.seat_id === live.seat_id);
    if (lowered(seat?.member || live.role) !== key) continue;
    if (seat?.origin === "user-thread") body.append(keptReplying(seat, live, thread));
    else if (live.background && seat?.origin !== "user-channel") {
      const progress = seat?.peer_status || doingNow(live) || live.title || t("working");
      body.append(drawnFrom(`active-member\n${live.seat_id}`, [progress, live.agent, live.provider, live.model],
        () => replying(seat || live, live, thread, progress)));
    }
  }
  page.append(body);

  // Its worktree and trials, as the Work pane draws one lane.
  const worktrees = (team.workspaces || []).filter((w) => lowered(w.name) === key);
  if (worktrees.length) {
    const trials = (team.merges || []).filter((x) => lowered(x.workspace) === key);
    const asking = (state.prompts || []).filter((p) => p.thread_id === thread.thread.id && p.kind === "apply" && lowered(p.workspace) === key);
    const { events } = workEvents(thread, worktrees, trials, asking);
    const shown = events.filter((e) => e.kind !== "turn");
    page.append(drawnFrom("graph", [shown, worktrees, trials], () => {
      const graph = text("div", "work-graph");
      drawEvents(graph, thread, shown, null, worktrees, trials);
      return graph;
    }));
  }
  page.settle();
  follow(host, stick);
}

el("member-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  const box = el("member-reply");
  const value = box.value.trim();
  const files = replyFiles().files.map((f) => f.path);
  if ((!value && !files.length) || !state.thread || !state.member) return;
  replyCarried.files = [];
  drawOutgoing(replyCarried);
  const member = memberOf(state.member)?.name || state.member;
  const also = el("member-also-box").checked;
  const root = state.replyParent?.root;
  const thread = state.thread;
  const draft = state.replyDraft;
  box.value = "";
  box.style.height = "auto";
  closeMentions();
  if (root) {
    try {
      await call("reply", { thread, root, text: value, files });
    } catch (error) {
      if (state.replyDraft === draft && !replyFiles().files.length) {
        for (const path of files) addOutgoing(path, null, null, replyCarried);
      }
      if (state.replyDraft === draft) box.value = [value, box.value].filter(Boolean).join("\n");
      else threadDrafts.set(draft, value);
      throw error;
    }
    await call("ensure_host", { thread });
    await refresh(true);
    return;
  }
  if (/^\/login(?:\s|$)/.test(value)) {
    await startLogin(value.slice(6).trim() || null);
    return;
  }
  await call("say", { thread: state.thread, to: null, text: value, member, alsoChannel: also, files });
  el("member-also-box").checked = false;
  await call("ensure_host", { thread: state.thread });
  await call("see_mentions", { thread: state.thread });
  await refresh(true);
});
el("member-reply").addEventListener("keydown", (event) => {
  if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
    event.preventDefault();
    el("member-form").requestSubmit();
  }
});
el("member-reply").addEventListener("input", (event) => {
  event.target.style.height = "auto";
  event.target.style.height = `${event.target.scrollHeight}px`;
});

/// Threads (N) --------------------------------------------------------------
/// The members that are working or have something waiting on the person.
const openThreads = () => (state.members || []).filter((m) => m.live || m.needs || needsLogin(m));

function drawThreadsControl() {
  const ctl = el("threads-ctl");
  const menu = el("threads-menu");
  const list = openThreads();
  ctl.hidden = !(state.members || []).length;
  ctl.textContent = `${t("Threads")} (${list.length})`;
  ctl.dataset.needs = String(list.some((m) => m.needs || needsLogin(m)));
  const rows = text("div");
  if (!list.length) rows.append(text("p", "empty", t("No thread is running or waiting.")));
  for (const m of list) {
    const row = text("button", "threads-row");
    row.type = "button";
    row.dataset.member = m.name;
    if (m.needs || needsLogin(m)) row.dataset.needs = m.needs || "login";
    row.append(face(m.agent, m.provider, m.model));
    row.append(text("span", "name", memberLabel(m.name)));
    row.append(text("span", "state", memberState(m).label));
    if (m.needs) row.append(text("span", "needs", t(NEEDS[m.needs] || m.needs)));
    row.addEventListener("click", () => showMember(m.name));
    rows.append(row);
  }
  settleRows(menu, rows);
}
el("threads-ctl").addEventListener("click", (event) => {
  event.stopPropagation?.();
  const menu = el("threads-menu");
  menu.hidden = !menu.hidden;
  el("threads-ctl").setAttribute("aria-expanded", String(!menu.hidden));
});
document.addEventListener("click", (event) => {
  if (!el("thread-head").contains?.(event.target)) {
    el("threads-menu").hidden = true;
    el("threads-ctl").setAttribute("aria-expanded", "false");
  }
});

/// @ -------------------------------------------------------------------------
/// Who typing `@` offers: the lead, every member of this conversation, and `@channel` last.
/// Running members first, then the most recently active; what follows the `@` is a prefix of
/// the name, the agent or the role.
function mentionCandidates(query) {
  const thread = state.view;
  const q = lowered(query);
  const last = (m) => Math.max((m.last_reply_at || 0) * 1000, m.ended_at || 0, m.started_at || 0);
  const all = (state.members || []).filter((m) => !m.left).map((m) => ({
    name: m.display_name || m.name, member: m.name, agent: m.agent, provider: m.provider, model: m.model, role: roleLabel(m.name, m.org_role),
    live: m.live, at: last(m), state: memberState(m).label, finished: !m.live && m.state !== "asking",
  }));
  if (thread) {
    const lead = leadOf(thread);
    const at = Math.max(0, ...thread.items.filter((i) => !i.member).map((i) => i.at || 0));
    all.push({ name: givenIn(thread.thread, "lead") || lead.name, member: "lead", agent: lead.agent, provider: lead.provider, model: lead.model, role: "lead", live: false, at, state: thread.thread.status === "working" ? t("working") : t("lead"), finished: false });
  }
  const hits = all
    .filter((c) => [c.name, c.member, c.agent, c.role].some((word) => lowered(word).startsWith(q)))
    .sort((a, b) => Number(b.live) - Number(a.live) || b.at - a.at);
  if ("channel".startsWith(q)) hits.push({ name: "channel", channel: true, state: t("everyone in the conversation") });
  return hits;
}

const picker = { box: null, list: null, items: [], index: 0, start: 0 };

function closeMentions() {
  if (picker.list) picker.list.hidden = true;
  picker.box = null;
  picker.items = [];
}

/// The `@word` being typed at the caret, if that is what is being typed.
function mentionQuery(box) {
  const caret = Math.min(box.selectionStart ?? box.value.length, box.value.length);
  const found = box.value.slice(0, caret).match(/(^|\s)@([\p{L}\p{N}_.\/-]*)$/u);
  return found ? { query: found[2], start: caret - found[2].length - 1, caret } : null;
}

function drawMentions() {
  const list = picker.list;
  list.replaceChildren();
  picker.items.forEach((c, index) => {
    const row = text("button", "mention-row");
    row.type = "button";
    row.setAttribute("role", "option");
    row.setAttribute("aria-selected", String(index === picker.index));
    if (c.slash) {
      row.dataset.name = c.slash;
      row.append(text("span", "name", `/${c.slash}`), text("span", "state", t(c.what)));
      row.addEventListener("mousedown", (event) => event.preventDefault());
      row.addEventListener("click", () => takeMention(index));
      list.append(row);
      return;
    }
    if (c.file) {
      const cut = c.name.lastIndexOf("/");
      row.dataset.name = c.name;
      row.append(drawn("file", "icon"), text("span", "name", c.name.slice(cut + 1)));
      if (cut > 0) row.append(text("span", "route-name", c.name.slice(0, cut)));
      row.addEventListener("mousedown", (event) => event.preventDefault());
      row.addEventListener("click", () => takeMention(index));
      list.append(row);
      return;
    }
    row.dataset.name = c.name;
    if (c.channel) row.append(text("span", "face channel", "#"));
    else row.append(face(c.agent, c.provider, c.model));
    row.append(text("span", "name", `@${c.name}`));
    if (c.member && lowered(c.name) !== lowered(c.role)) {
      row.append(text("span", "mention-role", c.role));
    }
    const route = [c.agent, c.model].filter(Boolean).join(" · ");
    if (route) row.append(text("span", "route-name", route));
    row.append(text("span", "state", c.finished ? `${t("done")} · ${t("mention to continue")}` : c.state));
    row.addEventListener("mousedown", (event) => event.preventDefault());
    row.addEventListener("click", () => takeMention(index));
    list.append(row);
  });
  list.hidden = !picker.items.length;
}

function takeMention(index) {
  const c = picker.items[index];
  const box = picker.box;
  if (!c || !box) return;
  if (c.slash) return void runSlash(c.slash);
  const found = mentionQuery(box);
  if (!found) return closeMentions();
  const insert = `@${c.name} `;
  box.value = box.value.slice(0, found.start) + insert + box.value.slice(found.caret);
  const caret = found.start + insert.length;
  if (box.setSelectionRange) box.setSelectionRange(caret, caret);
  box.selectionStart = box.selectionEnd = caret;
  closeMentions();
}

function watchMentions(box, list) {
  box.addEventListener("input", () => {
    const slash = box.id === "message" ? slashQuery(box) : null;
    if (slash !== null) {
      picker.box = box;
      picker.list = list;
      picker.items = SLASH.filter(([word]) => word.startsWith(slash)).map(([word, what]) => ({ slash: word, what }));
      picker.index = 0;
      drawMentions();
      return;
    }
    const found = mentionQuery(box);
    if (!found) return closeMentions();
    picker.box = box;
    picker.list = list;
    picker.items = mentionCandidates(found.query);
    picker.index = 0;
    drawMentions();
    // Files of the conversation's folder follow the people: `@src/ma…` names a path.
    const thread = state.thread;
    if (!thread || found.query.length < 2) return;
    const asked = (picker.asked = (picker.asked || 0) + 1);
    quietly("tree_find", { thread, query: found.query, by: "name", limit: 6 }).then((hits) => {
      const now = mentionQuery(box);
      if (asked !== picker.asked || picker.box !== box || !now || now.query !== found.query) return;
      const people = picker.items.filter((c) => !c.file);
      picker.items = [...people, ...(hits || []).map((hit) => ({ file: true, name: hit.path }))];
      picker.index = Math.min(picker.index, Math.max(0, picker.items.length - 1));
      drawMentions();
    });
  });
  box.addEventListener("keydown", (event) => {
    if (picker.box !== box || !picker.items.length) return;
    if (event.metaKey || event.ctrlKey) return;
    const n = picker.items.length;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      picker.index = (picker.index + (event.key === "ArrowDown" ? 1 : n - 1)) % n;
      drawMentions();
    } else if (event.key === "Tab" || event.key === "Enter") {
      event.preventDefault();
      takeMention(picker.index);
    } else if (event.key === "Escape") {
      event.preventDefault();
      closeMentions();
    }
  });
}
watchMentions(el("message"), el("mention-list"));
watchMentions(el("member-reply"), el("member-mentions"));

/// The members a message names, for a post that is for them and not for the lead.
function mentionedIn(value) {
  const names = [...value.matchAll(/(?<![\p{L}\p{N}_.@-])@([\p{L}\p{N}_.-]+)/gu)]
    .map((m) => lowered(m[1].replace(/[_.-]+$/, "")));
  return {
    members: (state.members || []).filter((m) =>
      names.includes(lowered(m.name)) || (m.display_name && names.includes(lowered(m.display_name)))).map((m) => m.name),
    lead: names.some((name) => ["lead", "channel", "all", "everyone", lowered(givenIn(state.view?.thread, "lead")) || "lead"].includes(name)),
  };
}

// The room ------------------------------------------------------------------
// Agents talk to each other here, and so can the person — delivered when the agent next reads
// its messages, which is a note on the table rather than an interruption.
/// A speaker's own colour, decided from the name so it is the same in every message and in
/// the roster beside them. Eight is enough for a table this size and they stay far apart.
function tone(name) {
  let hash = 0;
  for (const ch of name) hash = (hash * 31 + ch.codePointAt(0)) % 997;
  return String(hash % 8);
}

/// Everything a client reads is timed in milliseconds; the mailbox's own seconds are turned
/// into them before they leave the core, so there is one clock here.
const clock = (at) =>
  new Date(at).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

/// Who is in the room, and what each of them is doing. What they said is in the conversation.
async function drawRoom(thread) {
  const host = text("div");
  roomRows(host, thread);
  settleRows(el("room"), host);
}
function roomRows(host, thread) {
  const events = (state.said || []).filter((line) => line.kind !== "message");
  if (!events.length) {
    if (!thread.seats?.length && !state.said?.length) host.append(text("p", "empty", t("Nobody has come or gone yet.")));
    return;
  }
  for (const line of events.slice(-12)) {
    const what = line.kind === "status" ? line.text : line.kind;
    const row = text("div", "said system");
    row.append(drawn(
      line.kind === "joined" ? "log-in" : line.kind === "left" ? "log-out" : "activity",
    ));
    row.append(text("span", null, `${named(line)} ${what}`));
    host.append(row);
  }
}

el("say-form").addEventListener("submit", async (event) => {
  event.preventDefault();
  const box = el("say");
  const value = box.value.trim();
  if (!value || !state.thread) return;
  box.value = "";
  await call("say", { thread: state.thread, to: null, text: value });
  const thread = await readThread(state.thread);
  if (thread) await drawRoom(thread);
});

// Work -------------------------------------------------------------------
// The conversation's worktrees, read downwards as a git graph is: the person's own tree is the
// first column, each worktree a column of its own, and every event a row — a turn beginning, a
// worktree opened (a branch leaving the first column), its report, each merge trial, the apply
// question with its buttons, and its end: an applied merge rejoins the first column, a pull
// request leaves to the right, a worktree kept as a patch ends in a cross. The graph is the
// gutter of the rows, drawn a row at a time, so the words and the buttons sit on the event
// they belong to. Read from `v_team` and `v_merges`, which `orochi threads team` prints too,
// so a row the window cannot draw is a view that is missing something.

/// What a worktree still open says at its right edge: where it is on the way back.
function worktreeState(row) {
  if (row.trial_state === "clean") return { tone: "ask", label: `${t("trial")} ${t("clean")} · ${t("apply?")}` };
  if (row.trial_state === "conflicts") return { tone: "warn", label: `${t("trial")} ${t("conflicts")}` };
  if (row.trial_state === "resolving") return { tone: "warn", label: t("resolving") };
  if (row.trial_state) return { tone: "muted", label: `${t("trial")} ${row.trial_state}` };
  if (row.reported) return { tone: "muted", label: t("reported") };
  if (row.seat_state === "working" || row.seat_state === "asking") return { tone: "live", label: t("working…") };
  return { tone: "muted", label: t(row.seat_state || "open") };
}

/// What closing a worktree did, as its end row says it.
function worktreeEnd(row) {
  const closed = row.closed || {};
  const n = (list) => (list || []).length;
  switch (row.state) {
    case "applied":
    case "merged":
      return { tone: "ok", label: `${t(row.state)} · ${files(n(closed.merged))}`, detail: `${(closed.merged || []).join(", ")} → ${t("your tree")}` };
    case "pr":
      return { tone: "ok", label: t("pull request"), detail: closed.pr || closed.branch || "" };
    case "patch":
      return { tone: "warn", label: t("kept as a patch"), detail: closed.patch ? String(closed.patch).split("/").pop() : "" };
    case "failed":
      return { tone: "danger", label: t("failed"), detail: closed.error || "" };
    default:
      return { tone: "muted", label: t("closed"), detail: closed.error || t("changed nothing") };
  }
}

function files(n) {
  return n === 1 ? `1 ${t("file")}` : `${n} ${t("files")}`;
}

/// A trial's checks in a few words: which ran and passed, or which failed.
function checksPhrase(checks) {
  if (!checks || !checks.length) return t("no checks");
  const unstarted = checks.filter((c) => c.unavailable);
  if (unstarted.length === checks.length) return `${unstarted.map((c) => c.name).join(", ")} ${t("could not be started")}`;
  const failed = checks.filter((c) => c.passed === false);
  if (!failed.length) return `${checks.map((c) => c.name).join(", ")} ${t("passed")}`;
  return `${failed.map((c) => c.name).join(", ")} ${t("failed")}`;
}

/// An SVG element with its attributes set; the gutter is drawn, as the icons are.
function svgNode(tag, attributes = {}, klass) {
  const node = document.createElementNS("http://www.w3.org/2000/svg", tag);
  for (const [key, value] of Object.entries(attributes)) node.setAttribute(key, String(value));
  if (klass) node.setAttribute("class", klass);
  return node;
}

/// Scrolls the conversation to one of its turns, when the window can scroll.
async function showTurn(id) {
  const find = () => Array.from(el("timeline").querySelectorAll(".turn[data-turn]"))
    .find((node) => node.dataset.turn === id);
  // A turn before the ones held: read the rest, and go there.
  if (!find() && heldThreads.get(state.thread)?.from != null) await showEarlier(state.thread, null);
  find()?.scrollIntoView?.({ block: "start" });
}

const GRAPH_ROW = 26;
const GRAPH_COL = 18;

/// The column each worktree is drawn in: the first whose last one has ended, as git's graph does.
/// One each, a conversation of twenty worktrees was all lines, with its words pushed out of sight.
function workColumns(worktrees) {
  const ends = [];
  const columns = new Map();
  for (const row of [...worktrees].sort((a, b) => a.created_at - b.created_at)) {
    const free = ends.findIndex((end) => end < row.created_at);
    const at = free < 0 ? ends.length : free;
    ends[at] = row.state === "open" ? Infinity : row.closed_at || row.created_at;
    columns.set(row, at + 1);
  }
  return columns;
}

/// Every row of the graph, in the order it happened: a turn, a worktree opened, its report,
/// each trial of it, the apply question while it is open, and its end.
function workEvents(thread, worktrees, trials, asking) {
  const turns = new Map();
  for (const item of thread.items) {
    if (!item.at) continue;
    const turn = turns.get(item.turn) || { id: item.turn, from: item.at, to: item.at, origin: item.turn_origin, text: "" };
    turn.from = Math.min(turn.from, item.at);
    turn.to = Math.max(turn.to, item.at);
    if (item.kind === "user_message" && !turn.text) turn.text = item.text.split("\n")[0];
    turns.set(item.turn, turn);
  }
  const ordered = [...turns.values()].sort((a, b) => a.from - b.from);
  const last = ordered[ordered.length - 1];
  const running = last && thread.thread.status === "working" ? last : null;
  if (running) running.to = Date.now();
  // The graph is branches only: a helper's branch opened, worked on, reported, and merged into
  // the root. Messages are not events of it, so they do not draw a row.
  const events = [];
  const columns = workColumns(worktrees);
  worktrees.forEach((row) => {
    const column = columns.get(row);
    events.push({ at: row.created_at, kind: "open", row, column });
    if (row.reported && row.ended_at) events.push({ at: row.ended_at, kind: "report", row, column });
    for (const trial of trials.filter((m) => m.workspace === row.name && m.created_at >= row.created_at)) {
      events.push({ at: trial.created_at, kind: "trial", row, column, trial });
    }
    for (const prompt of asking.filter((p) => p.workspace === row.name)) {
      events.push({ at: prompt.created_at || Number.MAX_SAFE_INTEGER, kind: "ask", row, column, prompt });
    }
    if (row.state !== "open") events.push({ at: row.closed_at || row.created_at, kind: "close", row, column });
  });
  // A trial, report or end recorded in the same instant as a turn is what that turn was woken
  // with, so it comes first; the person's own message comes before what it set off.
  const rank = (event) => (event.kind === "turn" ? (event.turn.origin ? 1 : -1) : 0);
  events.sort((a, b) => a.at - b.at || rank(a) - rank(b));
  return { events, running };
}

/// One row's slice of the graph: the columns alive through it, the branch or return that
/// starts or ends here, and the mark of the event itself.
function gutter(event, index, events, running, worktrees) {
  const columns = workColumns(worktrees);
  const width = GRAPH_COL * (Math.max(0, ...columns.values()) + 1) + 10;
  const svg = svgNode("svg", { width, height: GRAPH_ROW, viewBox: `0 0 ${width} ${GRAPH_ROW}` }, "gutter");
  const mid = GRAPH_ROW / 2;
  const cx = (column) => 8 + GRAPH_COL * column;
  const leadX = cx(0);
  // The person's column, and a green bar on it while the lead is working now. Only what is
  // happening is marked: a line is a column that exists, a bar is someone at work in it.
  svg.append(svgNode("line", { x1: leadX, y1: 0, x2: leadX, y2: GRAPH_ROW }, "lane-line"));
  if (running && event.at >= running.from) svg.append(svgNode("rect", { x: leadX - 3, y: 0, width: 6, height: GRAPH_ROW }, "lane-work live"));
  // Each worktree's column, through the rows it is alive in.
  worktrees.forEach((row) => {
    const x = cx(columns.get(row));
    const opened = events.findIndex((e) => e.kind === "open" && e.row === row);
    const closed = events.findIndex((e) => e.kind === "close" && e.row === row);
    const reported = events.findIndex((e) => e.kind === "report" && e.row === row);
    const alive = index > opened && (closed === -1 || index < closed);
    const working = index > opened && reported === -1 && row.state === "open" && (row.seat_state === "working" || row.seat_state === "asking");
    if (alive) {
      svg.append(svgNode("line", { x1: x, y1: 0, x2: x, y2: GRAPH_ROW }, "lane-line"));
      if (working) svg.append(svgNode("rect", { x: x - 3, y: 0, width: 6, height: GRAPH_ROW }, "lane-work live"));
    }
    if (index === opened) {
      svg.append(svgNode("path", { d: `M${leadX},${mid - 8} C${leadX},${mid} ${x - 4},${mid - 4} ${x},${mid}` }, "lane-branch"));
      svg.append(svgNode("line", { x1: x, y1: mid, x2: x, y2: GRAPH_ROW }, "lane-line"));
    }
    if (index === closed) {
      svg.append(svgNode("line", { x1: x, y1: 0, x2: x, y2: mid }, "lane-line"));
      if (row.state === "applied" || row.state === "merged") {
        // A merge joins the first column at a node, as a merge commit does; no arrowhead.
        svg.append(svgNode("path", { d: `M${x},${mid - 6} C${x},${mid} ${leadX + 6},${mid} ${leadX},${mid}` }, "lane-apply"));
        svg.append(svgNode("circle", { cx: leadX, cy: mid, r: 5 }, "lane-landed"));
      } else if (row.state === "pr") {
        // A pull request leaves the conversation: the line runs out to its words.
        svg.append(svgNode("line", { x1: x, y1: mid, x2: width, y2: mid }, "lane-out"));
        svg.append(svgNode("circle", { cx: x, cy: mid, r: 4 }, "lane-open"));
      } else {
        const cross = svgNode("g", {}, "lane-end");
        cross.append(svgNode("line", { x1: x - 4, y1: mid - 4, x2: x + 4, y2: mid + 4 }));
        cross.append(svgNode("line", { x1: x - 4, y1: mid + 4, x2: x + 4, y2: mid - 4 }));
        svg.append(cross);
      }
    }
  });
  // The event's own mark.
  if (event.kind === "turn") {
    svg.append(svgNode("circle", { cx: leadX, cy: mid, r: event.turn.origin ? 4 : 5 }, event.turn.origin ? "lane-node from" : "lane-node you"));
  } else if (event.kind === "open") {
    svg.append(svgNode("circle", { cx: cx(event.column), cy: mid, r: 4 }, "lane-open"));
  } else if (event.kind === "report") {
    svg.append(svgNode("rect", { x: cx(event.column) - 4, y: mid - 4, width: 8, height: 8 }, "lane-report"));
  } else if (event.kind === "trial") {
    svg.append(svgNode("circle", { cx: cx(event.column), cy: mid, r: 5 }, `lane-trial ${event.trial.state}`));
  } else if (event.kind === "ask") {
    svg.append(svgNode("circle", { cx: cx(event.column), cy: mid, r: 4 }, "lane-ask"));
  }
  return svg;
}

/// One row: the gutter, the words, and what sits at the right edge.
function workRow({ gutter: slice, key, detail, status, buttons, title, onClick, about }) {
  const row = text("div", "work-row");
  row.append(slice);
  const words = text("span", "words");
  words.append(text("span", "k", key));
  if (detail) words.append(text("span", "d", detail));
  if (about) {
    row.dataset.about = about;
    row.tabIndex = 0;
    for (const on of ["mouseenter", "focus"]) row.addEventListener(on, () => showWork(row));
    for (const off of ["mouseleave", "blur"]) row.addEventListener(off, hideWork);
  } else if (title) words.setAttribute("title", title);
  row.append(words);
  const right = text("span", "s");
  if (status) {
    const pill = text("span", "pill", status.label);
    pill.dataset.tone = status.tone;
    right.append(pill);
  }
  for (const button of buttons || []) right.append(button);
  row.append(right);
  if (onClick) {
    row.classList.add("clickable");
    row.addEventListener("click", onClick);
  }
  return row;
}

/// What each row of a drawn graph is about, by its `data-about`: read when it is pointed at, so a
/// row kept from an earlier drawing says what holds now.
const workFacts = new Map();
let workShown = null;

function hideWork() {
  workShown = null;
  el("work-card").hidden = true;
}
document.addEventListener("scroll", hideWork, true);

/// The work a row stands for, beside it: what was asked, who did it, the files, how the trial
/// merge and its checks went, and what the member said of it.
function showWork(row) {
  const known = workFacts.get(row.dataset.about);
  if (!known) return;
  const { worktree, trial, thread } = known;
  const card = el("work-card");
  card.replaceChildren();
  const closed = worktree.closed || {};
  const line = (name, value, tone) => {
    if (!value) return;
    const fact = text("div", "fact");
    if (tone) fact.dataset.tone = tone;
    fact.append(text("span", "k", name), text("span", "v", value));
    card.append(fact);
  };
  const named = (name, paths, tone) => {
    if (!paths?.length) return;
    const list = text("div", "files");
    if (tone) list.dataset.tone = tone;
    list.append(text("div", "k", `${name} · ${files(paths.length)}`));
    for (const path of paths.slice(0, 12)) list.append(text("div", "path", path));
    if (paths.length > 12) list.append(text("div", "k", t("and {n} more").replace("{n}", paths.length - 12)));
    card.append(list);
  };
  const end = worktree.state === "open" ? worktreeState(worktree) : worktreeEnd(worktree);
  card.append(text("b", null, worktree.title || worktree.name));
  line(t("Member"), [seatLabel(thread.thread, worktree.name, false), worktree.agent, worktree.model, worktree.reasoning].filter(Boolean).join(" · "));
  const took = worktree.started_at && worktree.ended_at ? span(worktree.ended_at - worktree.started_at) : null;
  line(t("Time"), [`${clock(worktree.created_at)}${worktree.closed_at ? ` – ${clock(worktree.closed_at)}` : ""}`, took].filter(Boolean).join(" · "));
  line(t("Result"), end.label, end.tone);
  line(t("pull request"), closed.pr);
  line(t("Branch"), closed.branch);
  if (closed.patch) line(t("patch"), String(closed.patch).split("/").pop());
  if (trial) {
    line(`${t("trial")} #${trial.n}`, `${t(trial.state)}${trial.state === "running" ? "" : ` · ${checksPhrase(trial.checks)}`}`);
  }
  const changed = closed.changed?.length ? closed.changed : closed.merged?.length ? closed.merged : trial?.files;
  named(t("Changed"), changed);
  named(t("overlap"), trial?.overlap, "warn");
  named(t("conflicts"), trial?.conflicts?.length ? trial.conflicts : closed.conflicts, "warn");
  line(t("Reason"), trial?.error || closed.error, "danger");
  // The member's last words while this worktree was its own; a name can be hired again.
  const said = thread.items.filter((i) => i.kind === "agent_message" && i.text?.trim()
    && lowered(i.member) === lowered(worktree.name)
    && i.at >= worktree.created_at && (!worktree.closed_at || i.at <= worktree.closed_at)).at(-1);
  if (said) card.append(text("div", "said", clipped(withoutStatus(said.text), 400)));
  card.hidden = false;
  workShown = row;
  // Left of the row, where the conversation is, so it never covers the graph being read; under
  // it where there is no room. Always inside the window.
  const at = row.getBoundingClientRect();
  const wide = card.offsetWidth || 0;
  const high = card.offsetHeight || 0;
  const beside = at.left - wide - 8 >= 8;
  const left = beside ? at.left - wide - 8 : Math.min(at.left, window.innerWidth - wide - 8);
  const top = beside ? at.top : at.bottom + 4;
  card.style.setProperty("left", `${Math.max(8, left)}px`);
  card.style.setProperty("top", `${Math.max(8, Math.min(top, window.innerHeight - high - 8))}px`);
}

function clipped(words, most) {
  const said = words.trim();
  return said.length > most ? `${said.slice(0, most)}…` : said;
}

/// The rows of a work graph, one per event; the Work pane draws every worktree with them and a
/// thread draws its member's one.
function drawEvents(graph, thread, events, running, worktrees, trials = []) {
  // A row about a trial is about that one; the others are about the latest.
  const aboutOf = (worktree, trial) => {
    const own = trials.filter((m) => m.workspace === worktree.name && m.created_at >= worktree.created_at
      && (!worktree.closed_at || m.created_at <= worktree.closed_at));
    const key = `${worktree.id}\n${trial?.id || ""}`;
    workFacts.set(key, { worktree, trial: trial || own.at(-1) || null, thread });
    return key;
  };
  const called = (row) => seatLabel(thread.thread, row.name, false);
  events.forEach((event, index) => {
    const slice = gutter(event, index, events, running, worktrees);
    if (event.kind === "turn") {
      const { turn } = event;
      const who = turn.origin === "merge" ? t("from the merge") : turn.origin ? t("from the helpers") : t("you");
      graph.append(
        workRow({
          gutter: slice,
          key: who,
          detail: turn.origin ? "" : turn.text,
          status: { tone: "muted", label: clock(turn.from) },
          title: `${who} · ${clock(turn.from)}`,
          onClick: () => showTurn(turn.id),
        }),
      );
      return;
    }
    const { row } = event;
    if (event.kind === "open") {
      graph.append(
        workRow({
          gutter: slice,
          key: called(row),
          detail: row.title || t("opened"),
          status: row.state === "open" ? worktreeState(row) : { tone: "muted", label: clock(row.created_at) },
          about: aboutOf(row),
        }),
      );
    } else if (event.kind === "report") {
      const detail = [row.agent, row.model, row.reasoning, row.started_at ? span(row.ended_at - row.started_at) : null].filter(Boolean).join(" · ");
      graph.append(workRow({ gutter: slice, key: t("reported"), detail, status: { tone: "muted", label: clock(row.ended_at) }, about: aboutOf(row) }));
    } else if (event.kind === "trial") {
      const { trial } = event;
      const parts = trial.state === "running" ? [t("merging…")] : [files(trial.files.length), checksPhrase(trial.checks)];
      if (trial.overlap.length) parts.push(`${t("overlap")} ${trial.overlap.join(", ")}`);
      if (trial.conflicts.length) parts.push(`${t("conflicts")} ${trial.conflicts.join(", ")}`);
      if (trial.error) parts.push(trial.error);
      const tone = trial.state === "clean" || trial.state === "applied" ? "ok"
        : trial.state === "conflicts" || trial.state === "resolving" || trial.state === "stale" ? "warn"
        : trial.state === "failed" ? "danger" : trial.state === "running" ? "live" : "muted";
      graph.append(workRow({ gutter: slice, key: `${t("trial")} #${trial.n}`, detail: parts.join(" · "), status: { tone, label: t(trial.state) }, about: aboutOf(row, trial) }));
    } else if (event.kind === "ask") {
      const { prompt } = event;
      const buttons = [];
      for (const [id, name] of prompt.options) {
        const button = text("button", "primary", t(name));
        button.type = "button";
        button.addEventListener("click", () => answer(prompt.id, id));
        buttons.push(button);
      }
      const no = text("button", null, t("Decline"));
      no.type = "button";
      no.addEventListener("click", () => answer(prompt.id, null));
      buttons.push(no);
      graph.append(workRow({ gutter: slice, key: t("apply?"), detail: prompt.detail || "", buttons, about: aboutOf(row) }));
    } else {
      const end = worktreeEnd(row);
      graph.append(
        workRow({
          gutter: slice,
          key: end.label,
          detail: end.detail,
          status: row.closed_at ? { tone: end.tone, label: clock(row.closed_at) } : null,
          about: aboutOf(row),
        }),
      );
    }
  });
}

function drawWork(thread, team) {
  const host = text("div");
  workRows(host, thread, team);
  // A question's buttons act on its row, which the page does not show.
  settleRows(el("work"), host, JSON.stringify([thread.thread.id, state.prompts]));
  // A row drawn again under a still pointer is a new one, and says nothing of being left.
  if (workShown && !document.body.contains(workShown)) hideWork();
}
function workRows(host, thread, team) {
  const worktrees = team.workspaces || [];
  const trials = team.merges || [];
  // The conversation's own worktree is the root of the tree: its branch is the base the helpers'
  // work is merged into, so it is drawn even when no helper has been opened.
  const own = thread.thread;
  if (own.worktree) {
    const root = text("div", "work-own");
    root.append(text("b", null, own.branch || t("This conversation's worktree")));
    root.append(text("span", null, own.cwd || ""));
    host.append(root);
  }
  if (!worktrees.length && !own.worktree) {
    host.append(text("p", "empty", t("No worktrees in this conversation.")));
    return;
  }
  if (!worktrees.length) {
    host.append(text("p", "empty", t("No helper worktrees in this conversation.")));
  }
  const asking = (state.prompts || []).filter((p) => p.thread_id === thread.thread.id && p.kind === "apply");
  const { events, running } = workEvents(thread, worktrees, trials, asking);
  const graph = text("div", "work-graph");
  drawEvents(graph, thread, events, running, worktrees, trials);
  host.append(graph);
  // What the marks mean, in one line: the graph is read by people who did not draw it.
  const legend = text("div", "work-legend");
  for (const [glyph, meaning] of [
    ["lane-node you", t("you")],
    ["lane-node from", t("Orochi's turn")],
    ["lane-open", t("worktree opened")],
    ["lane-report", t("reported")],
    ["lane-trial clean", t("trial")],
    ["lane-landed", t("applied")],
    ["lane-end", t("patch")],
    ["lane-work live", t("working now")],
  ]) {
    const item = text("span", "item");
    const svg = svgNode("svg", { width: 14, height: 14, viewBox: "0 0 14 14" }, "gutter");
    if (glyph === "lane-report") svg.append(svgNode("rect", { x: 3, y: 3, width: 8, height: 8 }, glyph));
    else if (glyph === "lane-end") {
      const cross = svgNode("g", {}, glyph);
      cross.append(svgNode("line", { x1: 3, y1: 3, x2: 11, y2: 11 }));
      cross.append(svgNode("line", { x1: 3, y1: 11, x2: 11, y2: 3 }));
      svg.append(cross);
    } else if (glyph === "lane-work live") svg.append(svgNode("rect", { x: 4, y: 0, width: 6, height: 14 }, glyph));
    else svg.append(svgNode("circle", { cx: 7, cy: 7, r: 4 }, glyph));
    item.append(svg);
    item.append(text("span", null, meaning));
    legend.append(item);
  }
  host.append(legend);
}

// The board -------------------------------------------------------------------
// Where the work stands, as tickets in four columns (docs/board-design.md). The core says what
// the tickets are (`team.board`) in the snapshot the other panes already read, so the board
// asks for nothing of its own and is drawn only while it is looked at. A ticket's node is kept
// while the ticket says the same, and one that changed place is seen going there.
const LANES = [
  ["todo", "To do", "circle"],
  ["doing", "Doing", "circle-dot"],
  ["blocked", "Blocked", "alert"],
  ["done", "Done", "check"],
];
/// Finished tickets shown before the rest are asked for: what is done matters least.
const DONE_SHOWN = 4;
/// The pane's width from which the lanes stand side by side (`@container` in app.css).
const BOARD_WIDE = 640;
const board = {
  thread: null, drawn: null, data: null, working: false, sign: "", stale: false,
  cards: new Map(), frame: null, detail: null, allDone: false, adding: false, editing: null,
  sending: false, dragged: 0, narrow: null, only: null,
};
const boardShown = () => !el("pane-board").hidden;
const boardTab = () => [...document.querySelectorAll(".tab")].find((tab) => tab.dataset.pane === "board");

/// What the conversation's board is now. Drawn at once when the pane is in sight; otherwise
/// only the tab's count moves and the drawing waits for the pane to be shown.
function drawBoard(thread, team) {
  const data = team.board || { tickets: [] };
  if (board.thread !== thread.thread.id) {
    if (state.panel === "ticket" || state.panel === "board-issues") closePanel();
    Object.assign(board, { thread: thread.thread.id, detail: null, allDone: false, adding: false, editing: null, only: null });
  }
  board.data = data;
  board.working = thread.thread.status === "working";
  const tab = boardTab();
  if (tab) {
    const done = data.tickets.filter((x) => x.status === "done").length;
    if (data.tickets.length) tab.dataset.count = `${done}/${data.tickets.length}`;
    else delete tab.dataset.count;
    tab.dataset.blocked = String(data.tickets.some((x) => x.status === "blocked"));
  }
  if (boardShown()) paintBoard();
  else board.stale = true;
}

/// The owner of a ticket as the channel knows it: a face and the name the person calls it.
const ticketOwner = (x) => (x.owner ? (state.members || []).find((m) => lowered(m.name) === lowered(x.owner)) : null);
/// Creating a task does not assign it to its author.
function ticketHolder(x) {
  if (x.owner) return lowered(x.owner);
  if (x.by === "you" || x.by === "part" || x.id.startsWith("w:") || x.queued) return "(unassigned)";
  return "lead";
}
function ticketPortrait(x) {
  const key = ticketHolder(x);
  if (key === "(unassigned)") return null;
  const member = key === "lead" && state.view ? leadOf(state.view) : ticketOwner(x);
  return {
    role: key === "lead" ? key : member?.role || member?.name || x.owner,
    lead: key === "lead", agent: member?.agent, provider: member?.provider, model: member?.model,
  };
}
/// Whoever left the team with all they held done is one row among the holders, not one each:
/// a long conversation had listed every member it ever had.
const LEFT = "(left)";
const boardHolder = (x) => {
  const key = ticketHolder(x);
  return board.gone?.has(key) ? LEFT : key;
};
function goneHolders(data) {
  const open = new Set(data.tickets.filter((x) => x.status !== "done").map(ticketHolder));
  const gone = (state.members || []).filter((m) => m.left && !open.has(lowered(m.name))).map((m) => lowered(m.name));
  return new Set(gone.length > 1 ? gone : []);
}

function paintBoard() {
  const { data } = board;
  if (!data) return;
  board.stale = false;
  // "12m" on a ticket under way is said again as the minutes pass, when something is drawn anyway.
  const minute = data.tickets.some((x) => x.status === "doing" && x.at) ? Math.floor(Date.now() / 60000) : 0;
  const faces = data.tickets.map((x) => [ticketPortrait(x), assignee(x)]);
  board.gone = goneHolders(data);
  const sign = JSON.stringify([board.thread, data, faces, board.working, board.allDone,
    board.adding, board.editing, board.only, minute, [...board.gone]]);
  if (sign === board.sign) return;
  board.sign = sign;
  // A conversation just opened is shown as it stands; only what changes afterwards moves.
  const before = board.drawn === board.thread ? ticketPlaces() : null;
  if (board.drawn !== board.thread) board.cards = new Map();
  board.drawn = board.thread;
  const frame = boardFrame();
  const all = data.tickets.length;
  const done = data.tickets.filter((x) => x.status === "done").length;
  frame.progress.hidden = !all;
  frame.bar.style.setProperty("--done", `${all ? Math.round((done / all) * 100) : 0}%`);
  setText(frame.count, all ? `${done} / ${all}` : "");
  frame.next.hidden = !data.next_step;
  setText(frame.next.words, data.next_step || "");
  frame.empty.hidden = Boolean(all) || board.adding;
  frame.cols.hidden = !all && !board.adding;

  const kept = new Map();
  for (const [status, , ] of LANES) {
    const lane = frame.lanes[status];
    let tickets = data.tickets.filter((x) => x.status === status);
    // What was finished last is on top, and what is under way longest.
    if (status === "done") tickets = [...tickets].sort((a, b) => (b.at || 0) - (a.at || 0));
    setText(lane.count, String(tickets.length));
    lane.node.dataset.empty = String(!tickets.length);
    const hidden = status === "done" && !board.allDone ? Math.max(0, tickets.length - DONE_SHOWN) : 0;
    if (hidden) tickets = tickets.slice(0, DONE_SHOWN);
    lane.more.hidden = !hidden && !(status === "done" && board.allDone && tickets.length > DONE_SHOWN);
    setText(lane.more, hidden ? `${t("Show all")} (${hidden + DONE_SHOWN})` : t("Show fewer"));
    const nodes = tickets.map((x) => {
      const own = JSON.stringify([x, faces[data.tickets.indexOf(x)], board.editing === x.id, minute]);
      const had = board.cards.get(x.id);
      // One being reworded is left alone whatever arrives: the words typed are in it.
      const card = had && (had.sign === own || (board.editing === x.id && had.editing)) ? had
        : { sign: own, node: ticketNode(x), editing: board.editing === x.id };
      kept.set(x.id, card);
      return card.node;
    });
    if (status === "todo" && board.adding) nodes.unshift(boardComposer());
    arrange(lane.cards, nodes);
  }
  board.cards = kept;
  if (state.panel === "ticket") drawTicket();
  boardPeople(frame, data);
  boardMoves(frame, data);
  for (const [id, card] of kept) {
    const x = data.tickets.find((y) => y.id === id);
    if (board.only && x && boardHolder(x) !== board.only) card.node.dataset.dim = "true";
    else delete card.node.dataset.dim;
  }
  boardNotes(frame, data);
  frame.foot.hidden = frame.people.hidden && frame.moves.hidden && frame.notes.hidden;
  if (before) moveTickets(before);
  if (board.adding) {
    const composer = boardComposer();
    setText(composer.hint, board.working
      ? t("Enter adds it and hands it to the team now")
      : t("Enter adds it · ask the team for it when you want it started"));
  }
}

/// The pane's own nodes, made once: what is in them changes, they do not.
function boardFrame() {
  const host = el("pane-board");
  if (board.frame && board.frame.head.parentNode === host) return board.frame;
  const head = text("div", "board-head");
  const progress = text("div", "board-progress");
  const bar = text("div", "board-bar");
  bar.append(text("i"));
  const count = text("span", "board-count");
  progress.append(bar, count);
  const add = text("button", "board-add");
  add.type = "button";
  add.append(drawn("plus"), text("span", null, t("Task")));
  add.title = t("Add a task of your own");
  add.addEventListener("click", () => {
    board.adding = !board.adding;
    paintBoard();
    if (board.adding) boardComposer().field.focus?.();
  });
  const wide = text("button", "board-wide");
  wide.type = "button";
  wide.append(drawn("columns"));
  wide.title = t("Widen the board, or put it back");
  wide.setAttribute("aria-label", wide.title);
  const resizeBoard = () => {
    if (widthOf("right") >= BOARD_WIDE) return setWidth("right", board.narrow);
    board.narrow = widths.right;
    // Room for the four lanes, and the conversation keeps more than its narrowest column.
    const room = (window.innerWidth || 1440) - widthOf("left") - 520;
    setWidth("right", Math.max(BOARD_WIDE + 40, Math.min(880, room)));
  };
  wide.addEventListener("click", resizeBoard);
  const github = text("button", "board-wide board-github");
  github.append(drawn("github"));
  github.title = t("Import GitHub issue");
  github.setAttribute("aria-label", github.title);
  github.addEventListener("click", importIssues);
  head.append(progress, github, add, wide);

  menuOn(host, (event) => {
    if (systemMenu(event.target)) return [];
    const status = event.target?.closest?.(".lane")?.dataset.status;
    const tickets = board.data.tickets.filter(x => !status || x.status === status);
    return [
      { key: "add", label: "Add a task of your own", icon: "plus", run: () => {
        board.adding = true;
        paintBoard();
        boardComposer().field.focus?.();
      } },
      { key: "issues", label: "Import GitHub issue", icon: "github", run: importIssues },
      { key: "wide", label: "Widen the board, or put it back", icon: "columns", run: resizeBoard },
      board.only && { key: "clear", label: "Show all assignees", run: () => { board.only = null; paintBoard(); } },
      !lanes.done.more.hidden && { key: "more", label: board.allDone ? "Show fewer" : "Show all", run: () => {
        board.allDone = !board.allDone;
        paintBoard();
      } },
      tickets.length > 0 && { key: "copy", label: status ? "Copy tickets in this column" : "Copy board", icon: "copy",
        run: () => copyText(tickets.map(x => [ticketStatus(x.status), x.title, assignee(x)].join(" · ")).join("\n")) },
    ];
  }, { selectable: true });

  const next = text("div", "board-next");
  next.append(text("span", "label", t("next")));
  next.words = text("span", "words");
  next.append(next.words);

  const empty = text("div", "board-empty");
  empty.append(
    text("strong", null, t("Nothing on the board yet")),
    text("p", null, t("What the agents plan and take on appears here as tickets, and moves as they work. You can add tasks of your own.")),
  );

  const cols = text("div", "board-cols");
  const lanes = {};
  for (const [status, label, glyph] of LANES) {
    const node = text("section", "lane");
    node.dataset.status = status;
    const laneHead = text("header", "lane-head");
    const count_ = text("span", "count", "0");
    laneHead.append(drawn(glyph, "glyph"), text("span", "label", t(label)), count_);
    const cards = text("div", "lane-cards");
    const more = text("button", "lane-more");
    more.type = "button";
    more.hidden = true;
    more.addEventListener("click", () => {
      board.allDone = !board.allDone;
      paintBoard();
    });
    node.append(laneHead, cards, more);
    cols.append(node);
    lanes[status] = { node, cards, count: count_, more };
  }
  // Under the lanes: who has what, what moved last, and what the lead left open.
  const section = (klass, label) => {
    const node = text("section", `board-sec ${klass}`);
    node.list = text("div", "board-list");
    node.append(text("h4", null, t(label)), node.list);
    node.hidden = true;
    return node;
  };
  const people = section("board-people", "By owner");
  const moves = section("board-moves", "Recent moves");
  const notes = text("div", "board-notes");
  const foot = text("div", "board-foot");
  foot.append(people, moves, notes);
  board.frame = { head, progress, bar, count, next, empty, cols, lanes, foot, people, moves, notes, lists: {} };
  arrange(host, [head, next, empty, cols, foot]);
  return board.frame;
}

/// Who has how much and what each is on now. A press leaves only that one's tickets lit.
function boardPeople(frame, data) {
  const held = new Map();
  for (const x of data.tickets) {
    const key = boardHolder(x);
    if (!key) continue;
    if (!held.has(key)) held.set(key, { key, tickets: [], owner: key === LEFT ? null : x.owner });
    held.get(key).tickets.push(x);
  }
  if (board.only && !held.has(board.only)) board.only = null;
  // One holder is the whole board over again.
  frame.people.hidden = held.size < 2;
  if (frame.people.hidden) return;
  const rows = [...held.values()].map((row) => {
    const member = row.owner ? memberOf(row.owner) : null;
    const who = row.key === LEFT ? null : ticketPortrait(row.tickets[0]);
    const count = (status) => row.tickets.filter((x) => x.status === status).length;
    const now = row.tickets.find((x) => x.live && x.doing) || row.tickets.find((x) => x.status === "doing")
      || row.tickets.find((x) => x.status === "blocked");
    return {
      key: row.key,
      face: who,
      name: row.key === LEFT ? t("{n} left the team").replace("{n}", board.gone.size)
        : row.key === "(unassigned)" ? t("Unassigned") : row.key === "lead" ? t("lead") : member ? memberLabel(row.owner) : row.owner,
      now: now ? (now.live && now.doing) || now.title : "",
      stuck: Boolean(now && now.status === "blocked"),
      tally: LANES.map(([status]) => count(status)),
      on: board.only === row.key,
    };
  });
  const said = JSON.stringify(rows);
  if (frame.people.said === said) return;
  frame.people.said = said;
  arrange(frame.people.list, rows.map((row) => {
    const node = text("button", "board-person");
    node.type = "button";
    node.dataset.key = row.key;
    node.dataset.on = String(row.on);
    node.setAttribute("aria-pressed", String(row.on));
    node.title = t("Show only this one's tickets");
    if (row.face) node.append(person(row.face));
    else node.append(drawn(row.key === LEFT ? "archive" : "you", "glyph"));
    node.append(text("span", "name", row.name));
    const now = text("span", "now", row.now);
    if (row.stuck) now.dataset.stuck = "true";
    node.append(now);
    const all = row.tally.reduce((a, b) => a + b, 0);
    const tally = text("span", "tally");
    LANES.forEach(([status], index) => {
      if (!row.tally[index]) return;
      const part = text("i");
      part.dataset.status = status;
      part.style.flexGrow = String(row.tally[index]);
      tally.append(part);
    });
    node.append(tally, text("span", "count", `${row.tally[3]}/${all}`));
    node.addEventListener("click", () => {
      board.only = board.only === row.key ? null : row.key;
      paintBoard();
    });
    return node;
  }));
}

/// The tickets that moved last, newest first: what happened while nobody was looking.
const MOVES_SHOWN = 6;
function boardMoves(frame, data) {
  const moved = data.tickets.filter((x) => x.at).sort((a, b) => b.at - a.at).slice(0, MOVES_SHOWN);
  frame.moves.hidden = moved.length < 2;
  if (frame.moves.hidden) return;
  const rows = moved.map((x) => [x.id, x.status, x.title, since(x.at), x.owner ? memberLabel(x.owner) : ""]);
  const said = JSON.stringify(rows);
  if (frame.moves.said === said) return;
  frame.moves.said = said;
  arrange(frame.moves.list, rows.map(([id, status, title, when, who]) => {
    const node = text("button", "board-move");
    node.type = "button";
    node.dataset.id = id;
    node.dataset.status = status;
    const [, label, glyph] = LANES.find(([key]) => key === status) || LANES[0];
    node.title = t(label);
    node.append(drawn(glyph, "glyph"), text("span", "title", title));
    if (who) node.append(text("span", "who", who));
    node.append(text("span", "when", when));
    node.addEventListener("click", () => {
      openTicket(id);
      if (status === "done") board.allDone = true;
      paintBoard();
      board.cards.get(id)?.node.scrollIntoView?.({ block: "nearest", behavior: "smooth" });
    });
    return node;
  }));
}

/// What the lead left open.
function boardNotes(frame, data) {
  const sections = [];
  for (const [key, label, lines, open] of [
    ["questions", "Open questions", data.open_questions || [], true],
  ]) {
    if (!lines.length) continue;
    let section = frame.lists[key];
    if (!section) {
      section = document.createElement("details");
      section.className = "board-note";
      section.dataset.kind = key;
      section.open = open;
      section.head = text("summary");
      section.list = text("ul");
      section.append(section.head, section.list);
      frame.lists[key] = section;
    }
    setText(section.head, `${t(label)} · ${lines.length}`);
    const said = lines.join("\n");
    if (section.said !== said) {
      section.said = said;
      arrange(section.list, lines.map((line) => text("li", null, line)));
    }
    sections.push(section);
  }
  arrange(frame.notes, sections);
  frame.notes.hidden = !sections.length;
}

function assignee(x) {
  if (x.owner) return ticketOwner(x) ? memberLabel(x.owner) : x.owner;
  return ticketHolder(x) === "lead" ? t("lead") : t("Unassigned");
}

const ticketStatus = (status) => t(LANES.find(([key]) => key === status)?.[1] || status);

function openTicket(id) {
  board.issueBox = null;
  board.detail = id;
  board.detailSign = null;
  state.panel = "ticket";
  el("panel").dataset.kind = "ticket";
  el("panel-title").textContent = t("Ticket details");
  drawTicket();
  if (state.panel === "ticket") el("panel").showModal();
}

function drawTicket() {
  const x = board.data.tickets.find(item => item.id === board.detail);
  if (!x) return closePanel();
  const sign = JSON.stringify([x, assignee(x), ticketPortrait(x)]);
  if (sign === board.detailSign) return;
  board.detailSign = sign;
  const body = el("panel-body");
  const scroll = el("panel").open ? body.scrollTop : 0;
  body.replaceChildren(ticketNode(x, true));
  body.scrollTop = scroll;
}

function issueTitle(x) {
  return x.issue ? x.title.replace(" [" + x.issue.url + "]", "").trim() || x.title : x.title;
}

// Import creates an unasked local task. GitHub text never starts a writer.
async function importIssues() {
  const thread = board.thread;
  state.panel = "board-issues";
  const dialog = el("panel");
  dialog.dataset.kind = "ticket";
  el("panel-title").textContent = t("Import GitHub issue");
  const host = text("div", "board-issues");
  el("panel-body").replaceChildren(host);
  dialog.showModal();
  host.append(text("p", "empty", "GitHub…"));
  try {
    const data = await invoke("board_issues", { thread, link: null });
    if (thread !== board.thread || state.panel !== "board-issues") return;
    host.replaceChildren(text("strong", null, data.repository));
    if (!data.issues.length) host.append(text("p", "empty", t("No open issues.")));
    let saving = false;
    for (const issue of data.issues) {
      const linked = () => board.data.tickets.find(x => x.issue?.url === issue.url);
      const button = text("button", "board-issue");
      button.append(drawn("github"), text("span", null, "#" + issue.number + " " + issue.title));
      if (linked()) button.append(text("small", null, t("On board")));
      button.addEventListener("click", async () => {
        if (thread !== board.thread || saving) return;
        const existing = linked();
        if (existing) {
          closePanel();
          return openTicket(existing.id);
        }
        saving = true;
        try {
          await invoke("task_add", { thread, title: issue.title + " [" + issue.url + "]" });
          if (host.parentNode === el("panel-body") && state.panel === "board-issues" && board.thread === thread) closePanel();
          await refresh(false);
        } catch (e) { report(e.message || String(e)); }
        finally { saving = false; }
      });
      host.append(button);
    }
  } catch (e) { host.replaceChildren(text("p", "empty", e.message || String(e))); }
}

function linkedIssue(x) {
  const { url, number, repository } = x.issue;
  const thread = board.thread;
  // Live progress redraws the ticket. Only a fresh opening or Refresh contacts GitHub.
  if (board.issueBox?.url === url && board.issueBox.title === x.title) return board.issueBox.node;
  const box = text("div", "ticket-issue");
  board.issueBox = { url, title: x.title, node: box };
  const head = text("strong", null, repository + " #" + number);
  const info = text("div");
  const refreshIssue = text("button", "link", t("Refresh"));
  const open = text("button", "link", t("Open on GitHub"));
  open.hidden = true;
  open.addEventListener("click", () => call("open_issue", { root: state.cwd, number }));
  const load = async () => {
    refreshIssue.disabled = true;
    info.textContent = "GitHub…";
    open.hidden = true;
    try {
      const { issues, projects } = await invoke("board_issues", { thread, link: url });
      const issue = issues[0];
      info.replaceChildren(text("div", null, [t(issue.state === "open" ? "Open issue" : "Closed issue"),
        ...issue.assignees.map(name => "@" + name)].join(" · ")));
      if (issue.title !== issueTitle(x)) info.append(text("div", null, issue.title));
      if (projects == null) info.append(text("small", null, t("Projects unavailable")));
      else for (const project of projects) info.append(text("div", null, "Projects · " + project));
      open.hidden = PEER;
    } catch (e) { info.textContent = e.message || String(e); }
    finally { refreshIssue.disabled = false; }
  };
  refreshIssue.addEventListener("click", load);
  box.append(head, info, refreshIssue, open);
  load();
  return box;
}

function ticketDetails(x) {
  const details = text("div", "ticket-details");
  const when = x.at ? " · " + new Date(x.at).toLocaleString() : "";
  details.append(text("strong", null, ticketStatus(x.status) + when));
  if (x.live) details.append(text("span", "ticket-live", t("Working now")));
  if (x.behind) details.append(text("p", null, t(x.behind === "ended"
    ? "Its owner is no longer working and the lead has not moved this step. The lead is told at its next turn."
    : "It still says under way and nobody is at work. The lead is told at its next turn.")));
  if (x.issue) details.append(linkedIssue(x));
  if (x.checklist?.length) {
    details.append(text("div", "ticket-heading", t("Its own checklist")));
    for (const [status, title] of x.checklist) {
      const row = text("div", "ticket-step");
      row.dataset.status = status;
      row.append(text("span", null, ticketStatus(status)), text("span", null, title));
      details.append(row);
    }
  }
  return details;
}

function ticketNode(x, open = false) {
  const mine = x.by === "you";
  const node = text("article", "ticket");
  node.dataset.id = x.id;
  node.dataset.by = x.by;
  node.dataset.status = x.status;
  if (x.live) node.dataset.live = "true";
  if (open) node.dataset.open = "true";
  if (mine && !open) node.dataset.mine = "true";
  if (!open) {
    node.tabIndex = 0;
    node.setAttribute("aria-haspopup", "dialog");
  }
  if (board.editing === x.id) node.append(ticketEditor(x));
  else node.append(text("div", "ticket-title", issueTitle(x)));
  if (x.live && x.doing) node.append(text("div", "ticket-doing", x.doing));
  if (x.queued && x.note !== "waiting for a free member") node.append(text("div", "ticket-note", t("waiting for a free member")));
  if (x.note && x.by !== "part") node.append(text("div", "ticket-note", t(x.note)));

  const meta = text("div", "ticket-meta");
  const member = ticketOwner(x);
  const who = text("span", "who");
  who.title = assignee(x);
  who.append(text("span", null, t("Assignee")));
  const portrait = ticketPortrait(x);
  if (portrait) who.append(person(portrait));
  who.append(text("span", "name", who.title));
  meta.append(who);
  if (x.issue) {
    const link = text("span", "chip github-issue");
    link.title = x.issue.url;
    link.append(drawn("github"), text("span", null, "#" + x.issue.number));
    meta.append(link);
  }
  if (x.task) meta.append(text("span", "chip", `#${x.task}`));
  if (x.by === "part") meta.append(text("span", "chip", x.wave === null || x.wave === undefined ? x.note : `${x.note} · ${t("wave")} ${x.wave + 1}`));
  if (x.progress) {
    const [done, total] = x.progress;
    const progress = text("span", "ticket-progress");
    const bar = text("span", "bar");
    bar.style.setProperty("--done", `${total ? Math.round((done / total) * 100) : 0}%`);
    bar.append(text("i"));
    progress.append(bar, text("span", null, `${done}/${total}`));
    progress.title = t("Its own checklist");
    meta.append(progress);
  }
  if (x.needs === "asking" || x.needs === "mention") meta.append(text("span", "chip needs", t("waiting for you")));
  if (mine && !x.asked && x.status === "todo") meta.append(text("span", "chip quiet", t("not asked yet")));
  if (x.by === "request") meta.append(text("span", "chip quiet", t("request")));
  if (x.behind) {
    const ended = x.behind === "ended";
    const chip = text("span", "chip behind", t(ended ? "owner finished, not updated" : "nobody is on it"));
    chip.title = t(ended ? "Its owner is no longer working and the lead has not moved this step. The lead is told at its next turn." : "It still says under way and nobody is at work. The lead is told at its next turn.");
    meta.append(chip);
  }
  if (x.at && x.status !== "todo") {
    const when = text("span", "when");
    if (x.live) when.append(text("span", "pulse"));
    when.append(text("span", null, since(x.at)));
    meta.append(when);
  }
  node.append(meta);

  if (open && board.editing !== x.id) {
    node.append(ticketDetails(x));
    const acts = text("div", "ticket-acts");
    const act = (label, run, klass) => {
      const button = text("button", klass || null, t(label));
      button.type = "button";
      button.addEventListener("click", (event) => {
        event.stopPropagation?.();
        closePanel();
        run(event);
      });
      acts.append(button);
    };
    if (mine) {
      if (x.status === "todo" || !x.asked) act("Ask the team", () => askTask(x), "primary");
      act("Move", (event) => openMenu(event, ticketMenu(x).slice(0, LANES.length + 1)));
      act("Edit", () => editTask(x));
      act("Delete", () => removeTask(x), "danger");
    }
    if (member) {
      act("Open its thread", () => showMember(member.name));
    }
    if (acts.childNodes.length) node.append(acts);
  }

  if (open) return node;
  const show = () => {
    if (!board.editing) openTicket(x.id);
  };
  node.addEventListener("click", () => {
    // Letting go of a ticket that was carried is not a press, and neither is selecting its words.
    if (Date.now() - board.dragged < 400 || selecting()) return;
    show();
  });
  node.addEventListener("keydown", (event) => {
    if (event.target !== node || (event.key !== "Enter" && event.key !== " ")) return;
    event.preventDefault?.();
    show();
  });
  menuOn(node, (event) => systemMenu(event.target) ? [] : [
    { key: "details", label: "Ticket details", icon: "columns", run: show },
    member && { key: "thread", label: "Open its thread", icon: "message", run: () => showMember(member.name) },
    { key: "copy", label: "Copy title", icon: "copy", run: () => copyText(x.title) },
    ...(mine ? ["sep", ...ticketMenu(x)] : []),
  ], { selectable: true });
  if (mine) node.addEventListener("pointerdown", (event) => carryTicket(node, x, event));
  return node;
}

/// What the person can do with a task of their own: where it stands first, then the rest.
function ticketMenu(x) {
  return [
    { head: `#${x.task} ${x.title.length > 48 ? `${x.title.slice(0, 48)}…` : x.title}` },
    ...LANES.map(([status, label, glyph]) => ({
      key: `to-${status}`, label, icon: glyph, on: x.status === status, run: () => moveTask(x, status),
    })),
    "sep",
    ...(x.status === "todo" || !x.asked ? [{ key: "ask", label: "Ask the team", icon: "message", run: () => askTask(x) }] : []),
    { key: "edit", label: "Edit", icon: "pencil", run: () => editTask(x) },
    { key: "delete", label: "Delete", icon: "trash", danger: true, run: () => removeTask(x) },
  ];
}

/// The task in the person's words, typed over where it stands, as a name is in the sidebar.
function ticketEditor(x) {
  const field = document.createElement("textarea");
  field.className = "ticket-edit";
  field.rows = 2;
  field.value = x.title;
  field.setAttribute("aria-label", t("Edit"));
  let done = false;
  const finish = async (keep) => {
    if (done) return;
    done = true;
    board.editing = null;
    const title = field.value.trim();
    if (keep && title && title !== x.title) {
      x.title = title;
      await did("task_set", { thread: board.thread, n: x.task, title });
    }
    paintBoard();
    if (keep) refresh(false);
  };
  field.addEventListener("click", (event) => event.stopPropagation?.());
  field.addEventListener("pointerdown", (event) => event.stopPropagation?.());
  field.addEventListener("keydown", (event) => {
    event.stopPropagation?.();
    // Enter that only settles what an input method is composing is not the person's Enter.
    if (event.isComposing || event.keyCode === 229) return;
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault?.();
      finish(true);
    } else if (event.key === "Escape") {
      event.preventDefault?.();
      finish(false);
    }
  });
  field.addEventListener("blur", () => finish(true));
  return field;
}
function editTask(x) {
  board.editing = x.id;
  paintBoard();
  const field = board.cards.get(x.id)?.node.querySelectorAll(".ticket-edit")[0];
  field?.focus?.();
  field?.select?.();
}

/// Where the person's new task is typed: one node for as long as the window is open, so a
/// redraw under it takes neither the words nor the caret.
function boardComposer() {
  if (board.composer) return board.composer;
  const form = text("div", "ticket-new");
  const field = document.createElement("textarea");
  field.rows = 2;
  field.placeholder = t("What needs doing?");
  field.setAttribute("aria-label", t("Add a task of your own"));
  const hint = text("div", "hint");
  form.append(field, hint);
  field.addEventListener("keydown", (event) => {
    if (event.isComposing || event.keyCode === 229) return;
    if (event.key === "Enter" && !event.shiftKey) {
      event.preventDefault?.();
      addTask();
    } else if (event.key === "Escape") {
      event.preventDefault?.();
      board.adding = false;
      paintBoard();
    }
  });
  board.composer = Object.assign(form, { field, hint });
  return form;
}

/// The words a task is handed over in: the person's message, so it is said in their language.
const askWords = (x) => t("Please take task #{n} on the board: {title}").replace("{n}", x.task).replace("{title}", x.title);

async function addTask() {
  const field = boardComposer().field;
  const title = field.value.trim();
  const thread = board.thread;
  if (!title || board.sending || !thread) return;
  board.sending = true;
  field.value = "";
  try {
    const n = await invoke("task_add", { thread, title });
    // While the team is at work a new task is theirs at once; at rest it waits to be asked for.
    if (board.working) await handOver(thread, { task: n, title });
  } catch (error) {
    report(String(error));
    if (!field.value) field.value = title;
  }
  board.sending = false;
  await refresh(false);
}
async function handOver(thread, x) {
  await invoke("task_ask", { thread, n: x.task, text: askWords(x) });
  await call("ensure_host", { thread });
}
async function askTask(x) {
  const thread = board.thread;
  try {
    await handOver(thread, x);
  } catch (error) {
    report(String(error));
  }
  await refresh(true);
}
/// Shown where it was put at once; the store says the same a moment later.
async function moveTask(x, status) {
  if (x.status === status) return;
  x = board.data.tickets.find(item => item.id === x.id);
  if (!x) return;
  x.status = status;
  x.at = Date.now();
  paintBoard();
  await did("task_set", { thread: board.thread, n: x.task, status });
  refresh(false);
}
async function removeTask(x) {
  const thread = board.thread;
  board.data.tickets = board.data.tickets.filter((other) => other.id !== x.id);
  paintBoard();
  await did("task_delete", { thread, n: x.task });
  refresh(false);
}

/// A task of the person's own is carried to another lane. Followed on the window, as an edge is
/// (`dragEdge`), and begun only once the pointer has really moved, so a press stays a press.
function carryTicket(node, x, event) {
  if (event.button !== 0 || board.editing === x.id || event.target?.closest?.("button, textarea, input")) return;
  const from = { x: event.clientX, y: event.clientY };
  let ghost = null;
  let over = null;
  const move = (moved) => {
    if (!ghost) {
      if (Math.hypot(moved.clientX - from.x, moved.clientY - from.y) < 6) return;
      const rect = node.getBoundingClientRect();
      ghost = node.cloneNode(true);
      ghost.classList.add("ghost");
      Object.assign(ghost.style, { left: `${rect.left}px`, top: `${rect.top}px`, width: `${rect.width}px` });
      document.body.append(ghost);
      document.body.classList.add("carrying");
      node.dataset.carried = "true";
    }
    ghost.style.transform = `translate(${moved.clientX - from.x}px, ${moved.clientY - from.y}px) rotate(1.5deg)`;
    const lane = document.elementFromPoint?.(moved.clientX, moved.clientY)?.closest?.(".lane") || null;
    if (lane !== over) {
      if (over) delete over.dataset.over;
      over = lane;
      if (over) over.dataset.over = "true";
    }
  };
  const end = () => {
    for (const [type, fn] of listeners) window.removeEventListener(type, fn, true);
    if (!ghost) return;
    ghost.remove();
    document.body.classList.remove("carrying");
    delete node.dataset.carried;
    board.dragged = Date.now();
    const to = over?.dataset.status;
    if (over) delete over.dataset.over;
    if (to) moveTask(x, to);
  };
  const listeners = [["pointermove", move], ["pointerup", end], ["pointercancel", end], ["blur", end]];
  for (const [type, fn] of listeners) window.addEventListener(type, fn, true);
}

/// Where each ticket is on the screen, to tell afterwards which of them moved.
function ticketPlaces() {
  const places = new Map();
  for (const [id, card] of board.cards) {
    const rect = card.node.getBoundingClientRect?.();
    if (rect && (rect.width || rect.height)) places.set(id, rect);
  }
  return places;
}
/// A ticket that changed place goes there from where it was, and a new one comes in.
function moveTickets(before) {
  if (window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) return;
  for (const [id, card] of board.cards) {
    const node = card.node;
    if (!node.animate || !node.getBoundingClientRect) return;
    const was = before.get(id);
    if (!was) {
      node.animate([{ opacity: 0, transform: "translateY(6px)" }, { opacity: 1, transform: "none" }],
        { duration: 180, easing: "ease-out" });
      continue;
    }
    const now = node.getBoundingClientRect();
    const [dx, dy] = [was.left - now.left, was.top - now.top];
    if (Math.abs(dx) < 1 && Math.abs(dy) < 1) continue;
    node.animate([{ transform: `translate(${dx}px, ${dy}px)` }, { transform: "none" }],
      { duration: 280, easing: "cubic-bezier(.2, .8, .2, 1)" });
    // Across lanes it is news, and is marked as it lands.
    if (Math.abs(dx) > 8 || Math.abs(dy) > 40) {
      node.animate([{ boxShadow: "0 0 0 1px var(--text)" }, { boxShadow: "0 0 0 1px transparent" }],
        { duration: 900, easing: "ease-out" });
    }
  }
}

// Screens --------------------------------------------------------------------
// Everything that is not one conversation: what is working anywhere, which agents are ready,
// and what the routes have actually done.
// The roster: which of each agent's models the scheduler may use. A checkbox per model the
// agent last advertised here, and one per agent; unchecking every model takes the agent out,
// as `orochi roster set --off` does. A proposal is written down as the decision the moment it
// comes back, so the screen redraws from the roster as it now is rather than previewing it.
function drawRoster(host, roster) {
  const section = text("div", "roster-screen");
  const head = text("div", "roster-head");
  head.append(text("h3", null, t("Who may do the work")));
  const propose = text("button", null, t("Propose a roster"));
  propose.dataset.action = "propose";
  propose.addEventListener("click", async () => {
    propose.disabled = true;
    report(t("Asking an agent for a roster…"));
    try {
      const proposal = await call("suggest_roster", {});
      report(proposal?.why ? `Proposed: ${proposal.why}` : "Proposed.");
      await drawScreen();
    } catch (error) {
      report(`No proposal: ${error}`);
      propose.disabled = false;
    }
  });
  const refresh = text("button", null, t("Refresh models"));
  refresh.dataset.action = "refresh";
  refresh.addEventListener("click", async () => {
    refresh.disabled = true;
    refresh.textContent = t("Refreshing…");
    report(t("Starting every agent once to read what it offers…"));
    try {
      await call("refresh_models", {});
      await refreshLogins();
      report("");
      await drawScreen();
    } catch (error) {
      report(`Could not refresh: ${error}`);
      refresh.disabled = false;
    }
  });
  const detect = text("button", null, t("Find installed CLIs"));
  detect.type = "button";
  detect.title = t("Check this computer without starting an agent or contacting the registry.");
  detect.dataset.action = "detect-installed";
  detect.addEventListener("click", async () => {
    detect.disabled = true;
    try {
      const changes = await invoke("detect_installed", {});
      await drawScreen();
      report(changes?.found?.length
        ? t("Found on this computer") + " · " + changes.found.join(", ")
        : t("No new CLIs found."));
    } catch (error) {
      report(String(error));
    } finally {
      detect.disabled = false;
    }
  });
  head.append(detect, refresh, propose);
  section.append(head);
  const all = (roster?.agents || []).filter((a) => !a.routing_only);
  const entries = all.filter((a) => a.installed !== false);
  const absent = all.filter((a) => a.installed === false);
  if (!entries.length && !absent.length) {
    section.append(text("p", "empty", t("No agents are configured.")));
    host.append(section);
    return;
  }
  // A first look, before any agent has been started here: say what the button does once,
  // rather than once per agent.
  if (entries.length && entries.every((a) => !a.known.length)) {
    section.append(
      text(
        "p",
        "caveat first-look",
        t("Sign in and select the agents you want to use. Refresh models reads the model list from each enabled agent."),
      ),
    );
  }
  for (const agent of entries) {
    const card = text("div", "card roster-agent");
    card.dataset.agent = agent.id;
    const who = text("label", "who");
    const on = document.createElement("input");
    on.type = "checkbox";
    on.checked = agent.enabled;
    on.dataset.agent = agent.id;
    on.addEventListener("change", async () => {
      await call("set_roster", { agent: agent.id, models: agent.models, off: !on.checked });
      await drawScreen();
    });
    who.append(on, text("strong", null, agent.id));
    if (agent.provider && agent.provider !== agent.id) who.append(text("span", "where", agent.provider));
    const account = text("div", "roster-account");
    const setupAgent = state.setup.view?.agents?.find((a) => a.id === agent.id);
    const signedIn = agent.signed_in ?? setupAgent?.signed_in;
    const isSignedIn = signedIn === true && !loginNames.includes(agent.id);
    if (isSignedIn) who.append(text("span", "where roster-signed-in", t("signed in")));
    const sign = text("button", null, t(isSignedIn ? "Sign in again…" : "Sign in…"));
    sign.type = "button";
    sign.dataset.login = agent.id;
    sign.setAttribute("aria-label", t("Sign in to {name}…").replace("{name}", agent.id));
    sign.addEventListener("click", () => startLogin(agent.id));
    account.append(who, sign);
    card.append(account);
    if (!agent.known.length) {
      card.append(text("p", "caveat", t("No models listed yet.")));
      section.append(card);
      continue;
    }
    const list = text("div", "roster-models");
    const boxes = [];
    for (const model of agent.known) {
      const row = text("div", "roster-model");
      const pick = text("label", "pick");
      const box = document.createElement("input");
      box.type = "checkbox";
      box.checked = model.chosen;
      box.disabled = !agent.enabled;
      box.dataset.model = model.id;
      boxes.push(box);
      box.addEventListener("change", async () => {
        const chosen = boxes.filter((b) => b.checked).map((b) => b.dataset.model);
        // Every model checked is the same as no roster at all, and is written as such, so a
        // model the agent adds later is not left out by a list that happened to be complete.
        const every = chosen.length === boxes.length;
        await call("set_roster", {
          agent: agent.id,
          models: every ? [] : chosen,
          off: chosen.length === 0,
        });
        await drawScreen();
      });
      pick.append(box, text("code", null, model.id), text("span", "where", model.about));
      row.append(pick);
      // What this model is for, in the person's own words: kept as typed, read when a task
      // is routed, and a tilt toward this model for work that fits rather than a rule. It is
      // beside the label, not inside it: a click in it must not be a click on the checkbox.
      const note = document.createElement("input");
      note.type = "text";
      note.className = "note";
      note.placeholder = t("what you want it for…");
      note.value = model.note || "";
      note.dataset.model = model.id;
      note.addEventListener("change", async () => {
        await call("set_roster_note", { agent: agent.id, model: model.id, text: note.value });
        await drawScreen();
      });
      row.append(note);
      const selectors = [
        [t("Reasoning effort"), model.reasoning], [t("Session mode"), model.modes],
      ].filter(([, values]) => values?.length);
      if (selectors.length) row.append(text("div", "roster-selectors",
        selectors.map(([label, values]) => label + "  " + values.join(", ")).join("  ·  ")));
      list.append(row);
    }
    card.append(list);
    section.append(card);
  }
  section.append(
    text(
      "p",
      "caveat",
      t("Orochi selects checked models by cost and past results. Notes beside a model guide which tasks it gets. Propose a roster uses a model to select and save a list you can edit."),
    ),
  );
  // An agent Orochi knows of but this machine does not have: nothing to choose, so it is not
  // a card with a checkbox, only a line and the way to put it in.
  if (absent.length) {
    const missing = text("div", "roster-absent");
    missing.append(text("div", "where", t("Not on this machine")));
    for (const agent of absent) {
      const row = text("div", "roster-missing");
      row.dataset.agent = agent.id;
      row.append(text("strong", null, agent.id), text("span", "where", agent.provider));
      const setup = text("button", "link", t("Set up…"));
      setup.addEventListener("click", () => openSetup());
      row.append(setup);
      missing.append(row);
    }
    section.append(missing);
  }
  host.append(section);
}

// Only this local settings form can submit a launch. A registry response,
// conversation card or agent-provided link never supplies executable arguments.
function localAcpEditor(host, entry, taken, cancel) {
  const card = text("div", "card acp-registration");
  host.replaceChildren(card);
  card.append(text("strong", null, entry ? t(entry.name) : t("Local ACP launch")));
  if (entry?.setup) card.append(text("p", "acp-setup", t(entry.setup)));
  const grid = text("div", "profile-grid");
  card.append(grid);
  const controls = [];
  function field(parent, caption, key, value, tag = "input") {
    const label = text("label", "profile-field");
    const box = document.createElement(tag);
    if (tag === "input") box.type = "text";
    box.dataset.acp = key;
    box.spellcheck = false;
    box.autocomplete = "off";
    box.value = value;
    label.append(text("span", null, t(caption)), box);
    parent.append(label);
    controls.push(box);
    return box;
  }
  const id = field(grid, "Local agent ID", "id", entry?.id && !taken.has(entry.id) ? entry.id : "");
  id.placeholder = "my-agent";
  const name = field(grid, "Display name (optional)", "name", entry?.name || "");
  const version = field(grid, "ACP version", "protocol", "", "select");
  for (const [key, caption] of [["v1", "v1 (default)"], ["v2", "v2 (preview)"]]) {
    const option = text("option", null, t(caption));
    option.value = key;
    version.append(option);
  }
  version.value = entry?.acp_version || "v1";
  const provider = field(grid, "Provider ID (optional)", "provider", "");
  const program = field(card, "Executable name or absolute path", "command", entry?.command || "");
  program.placeholder = "/usr/local/bin/my-agent";
  const args = field(card, "Arguments, one per line", "args", (entry?.args || []).join("\n"), "textarea");
  args.rows = Math.min(7, Math.max(3, entry?.args?.length || 0));
  args.placeholder = "acp";
  card.append(text("div", "where", t("Keep spaces inside a single argument. Do not add shell quotes, API keys or tokens.")));
  card.append(text("p", "caveat", t("Only run a CLI you trust. Orochi opens a session in an empty folder without sending a prompt. The agent stays off until you enable it.")));
  const actions = text("div", "roster-head");
  const save = text("button", "primary", t("Check and register"));
  save.type = "button";
  save.dataset.action = "check-register-acp";
  const close = text("button", null, t("Cancel"));
  close.type = "button";
  close.dataset.action = "cancel-register-acp";
  close.addEventListener("click", cancel);
  const status = text("div", "acp-status");
  status.setAttribute("role", "status");
  actions.append(save, close, status);
  card.append(actions);
  save.addEventListener("click", async () => {
    if (save.disabled) return;
    const agent = id.value.trim();
    const launch = [program.value.trim(), ...args.value.split(/\r?\n/).filter((part) => part.trim())];
    if (!/^[a-z][a-z0-9_-]{0,63}$/.test(agent) || taken.has(agent)) {
      status.textContent = t("Use a new ID starting with a lowercase letter. Use lowercase letters, digits, hyphens and underscores.");
      id.focus?.();
      return;
    }
    if (!launch[0] || launch.some((part) => /<[^>]*>/.test(part))) {
      status.textContent = t("Enter an executable and replace all placeholders in angle brackets.");
      (launch[0] && !launch[0].includes("<") ? args : program).focus?.();
      return;
    }
    const request = { id: agent, name: name.value.trim() || null, provider: provider.value.trim() || null, protocol: version.value, launch };
    for (const control of [...controls, save, close]) control.disabled = true;
    status.textContent = t("Checking ACP in an empty folder…");
    let result;
    try {
      result = await invoke("register_agent", { request });
      if (result?.agent !== agent) throw new Error(t("Open the desktop app to check a local ACP agent."));
    } catch (error) {
      status.textContent = t("Could not register the local agent.") + " " + String(error);
      for (const control of [...controls, save, close]) control.disabled = false;
      return;
    }
    const login = result.failed === "authentication";
    if (login) await refreshLogins();
    await drawScreen();
    report(t(login ? "Registered {name}. Use Sign in… on its card to connect your account." :
      "Registered {name}. Enable it in the roster when ready.").replace("{name}", () => agent));
  });
  const focus = !id.value ? id : program.value.includes("<") ? program : args;
  focus.focus?.();
  card.scrollIntoView?.({ block: "nearest" });
}

// The harnesses under the roster: every agent CLI Orochi knows how to drive, what each said
// about itself when last asked, and the way to add one from the ACP registry. A check opens
// a session and reads what the agent advertises; it sends no prompt, so it spends nothing.
function drawHarnesses(host, rows, agents) {
  const enabled = new Map(agents.map((a) => [a.id, a.enabled]));
  const section = text("div", "roster-screen harness-screen");
  const head = text("div", "roster-head");
  head.append(text("h3", null, t("Harnesses")));
  const browse = text("button", null, t("Add from the ACP registry…"));
  browse.dataset.action = "registry";
  const local = text("button", null, t("Add local ACP agent…"));
  local.dataset.action = "register-acp";
  head.append(browse, local);
  const listing = text("div", "harness-registry");
  const editor = text("div", "harness-editor");
  section.append(head, editor, listing);
  const taken = new Set([...enabled.keys(), ...rows.map((row) => row.id)]);
  const configure = (entry, trigger) => {
    listing.hidden = true;
    local.disabled = browse.disabled = true;
    localAcpEditor(editor, entry, taken, () => {
      editor.replaceChildren();
      listing.hidden = false;
      local.disabled = false;
      browse.disabled = Boolean(listing.children.length);
      trigger.focus?.();
    });
  };
  local.addEventListener("click", () => configure(null, local));
  const findings = (report) => {
    const list = text("div", "harness-findings");
    if (report.failed) {
      list.append(text("div", "finding gap", `${report.agent} · ${t("could not be asked")} (${t(report.failed)})`));
      if (report.failed === "authentication") {
        const login = text("button", "link", t("Sign in…"));
        login.type = "button";
        login.setAttribute("aria-label", t("Sign in to {name}…").replace("{name}", report.agent));
        login.addEventListener("click", () => startLogin(report.agent));
        list.append(login);
      }
      return list;
    }
    const who = [report.name, report.version].filter(Boolean).join(" ");
    list.append(text("div", "where", `${report.agent}${who ? ` — ${who}` : ""} · ${(report.models || []).length} ${t("models")}`));
    for (const finding of report.findings || []) {
      const line = text("div", `finding ${finding.level}`);
      line.append(text("span", "level", finding.level), text("span", null, finding.what));
      list.append(line);
    }
    return list;
  };
  for (const row of rows) {
    const card = text("div", "card harness");
    card.dataset.harness = row.id;
    const who = text("div", "who");
    const label = row.name || row.id;
    who.append(text("strong", null, label));
    if (row.provider && row.provider !== label) who.append(text("span", "where", row.provider));
    if (row.acp_version === "v2") who.append(text("span", "where acp-protocol", t("ACP v2 preview")));
    if (row.registered) who.append(text("span", "where", t("Registered locally")));
    else if (row.detected) {
      const active = row.agents.some((id) => enabled.get(id));
      who.append(text("span", "where", t(active ? "detected on this machine" : "found on this machine — off until you turn it on above")));
      if (row.local_only) who.append(text("span", "where", t("Local CLI · outside the registry")));
    } else if (row.added) who.append(text("span", "where", t("added")));
    card.append(who);
    if (!row.agents.length) card.append(text("p", "caveat", t("No configured agent uses it.")));
    const results = text("div", "harness-results");
    const checked = new Map((row.checked || []).map((r) => [r.agent, r]));
    if ((row.detected || row.registered) && !checked.size) results.append(text("div", "where", t("ACP not checked yet")));
    for (const report of checked.values()) results.append(findings(report));
    for (const agent of row.agents) {
      const check = text("button", "link", t("Check {name}").replace("{name}", agent));
      check.dataset.check = agent;
      if (enabled.get(agent) === false) {
        const preview = (row.detected || row.registered) && agent === row.id;
        check.disabled = !preview;
        check.title = t(preview ? "Start this CLI in an empty folder. Send no prompt and leave it off." : "Enable this agent above to check it.");
      }
      check.addEventListener("click", async () => {
        check.disabled = true;
        report(t("Asking the agent what it offers…"));
        try {
          const answered = await invoke("check_agent", { agent });
          report("");
          if (answered?.failed) {
            // Only successful checks are kept on disk. Show the current failure
            // in place of a stale success without losing other agents' results.
            checked.set(agent, answered);
            results.replaceChildren(...Array.from(checked.values(), findings));
            check.disabled = false;
            if (answered.failed === "authentication") await refreshLogins();
            return;
          }
          await drawScreen();
          if (!answered) check.disabled = false;
        } catch (error) {
          report(`Could not check: ${error}`);
          check.disabled = false;
        }
      });
      card.append(check);
    }
    if (row.added) {
      const remove = text("button", "link", t("Remove"));
      remove.dataset.remove = row.id;
      remove.addEventListener("click", async () => {
        remove.disabled = true;
        try {
          await invoke("change_agent", { id: row.id, add: false });
          await drawScreen();
        } catch (error) {
          report(`Could not remove: ${error}`);
          remove.disabled = false;
        }
      });
      card.append(remove);
    }
    card.append(results);
    section.append(card);
  }
  browse.addEventListener("click", async () => {
    browse.disabled = true;
    const search = document.createElement("input");
    search.type = "text";
    search.dataset.action = "search-agents";
    search.value = "";
    search.placeholder = t("Search by agent, registry ID or command");
    search.setAttribute("aria-label", search.placeholder);
    const scope = document.createElement("select");
    scope.dataset.action = "filter-acp";
    scope.setAttribute("aria-label", t("Filter ACP agents"));
    for (const [value, label] of [
      ["all", "All ACP agents"], ["registry", "In the registry"],
      ["local", "Outside the registry"], ["setup", "Setup required"],
    ]) {
      const option = text("option", null, t(label));
      option.value = value;
      scope.append(option);
    }
    scope.value = "all";
    const count = text("span", "where");
    count.setAttribute("aria-live", "polite");
    const close = text("button", "link", t("Close"));
    const bar = text("div", "registry-search");
    bar.append(search, scope, count, close);
    const status = text("p", "caveat", t("Reading the ACP registry…"));
    status.setAttribute("role", "status");
    const matches = text("div", "registry-results");
    listing.replaceChildren(bar, status, matches);
    close.addEventListener("click", () => {
      listing.replaceChildren();
      browse.disabled = false;
      browse.focus?.();
    });
    search.focus?.();

    // Local rows are available while the registry is loading, including on
    // an offline computer. Only a live entry can ever grant an Add action.
    const catalog = (await call("agent_catalog", {})) || [];
    const byId = new Map(catalog.flatMap((entry) => entry.registry_ids.map((id) => [id, entry])));
    let results = [];
    const filter = () => {
      const query = search.value.trim().toLowerCase();
      const visible = results.filter(({ keys, source, setup }) =>
        keys.includes(query) && (scope.value === "all" || scope.value === source || (scope.value === "setup" && setup))
      ).map(({ row }) => row);
      count.textContent = query || scope.value !== "all" ? t("Matches · {count}").replace("{count}", visible.length) : "";
      matches.replaceChildren(...visible);
      matches.scrollTop = 0;
      if (!visible.length) matches.append(text("p", "empty", t("No matching ACP agents.")));
    };
    search.addEventListener("input", filter);
    scope.addEventListener("change", filter);
    const show = (entries) => {
      const liveIds = new Set(entries.map((entry) => entry.id));
      const items = entries.map((entry) => [entry, byId.get(entry.id)]);
      for (const local of catalog) {
        if (!local.registry_ids.some((id) => liveIds.has(id))) items.push([null, local]);
      }
      results = items.map(([entry, local]) => {
        const { id, name } = entry || local;
        const row = text("div", "registry-entry");
        row.dataset.entry = id;
        row.append(text("strong", null, entry ? (name || id) : t(name)), text("span", "where", [id, entry?.version].filter(Boolean).join(" ")));
        if (!entry) {
          const source = local.registry_ids.length ? t("Offline catalog") : t("Local CLI · outside the registry");
          row.append(text("span", "where", source));
        } else if (entry.way === "built_in") row.append(text("span", "where", `${t("built in")} (${entry.detail})`));
        else if (entry.way === "by_hand") row.append(text("span", "where", `${t("not installed by Orochi")}: ${entry.detail}`));
        else if (entry.added) row.append(text("span", "where", t("added")));
        else if (["npm", "archive", "python"].includes(entry.way)) {
          const add = text("button", "link", t("Add"));
          add.dataset.add = id;
          add.setAttribute("aria-label", t("Add") + " " + (name || id));
          add.addEventListener("click", async () => {
            add.disabled = true;
            report(`${t("Adding")} ${id}…`);
            try {
              const result = await invoke("change_agent", { id, add: true });
              const message = {
                needs_login: t("Installed {name}. Choose Sign in… to connect your account."),
                check_failed: t("Installed {name}, but the ACP check failed. Check its setup and try the connection again."),
                manual: t("Saved {name}. Automatic additions are off. Configure the agent in config.toml."),
              }[result];
              report(message ? message.replace("{name}", () => name || id) : `${t("Added")} ${id}.`);
              if (result === "needs_login") await refreshLogins();
              await drawScreen();
            } catch (error) {
              report(`${t("Could not add the agent.")} ${error}`);
              add.disabled = false;
            }
          });
          row.append(add);
        }
        if (local?.acp_version === "v2") row.append(text("span", "where acp-protocol", t("ACP v2 preview")));
        if (local?.setup) row.append(text("span", "where", t("Setup required")));
        if (local && (local.setup || entry?.way === "by_hand" || (!entry && !local.registry_ids.length && !taken.has(id)))) {
          const setup = text("button", "link", t("Configure…"));
          setup.type = "button";
          setup.dataset.configure = local.id;
          setup.setAttribute("aria-label", t("Configure…") + " " + t(local.name || local.id));
          setup.addEventListener("click", () => configure(local, setup));
          row.append(setup);
        }
        const launch = local ? [local.command, ...local.args].join(" ") : "";
        if (launch) row.append(text("code", "launch", launch));
        if (local?.docs?.startsWith("https://")) {
          const docs = text("button", "registry-guide", t("Setup guide"));
          docs.title = local.docs;
          docs.setAttribute("aria-label", t("Setup guide") + " " + t(local.name || local.id));
          docs.addEventListener("click", () => call("open_docs", { url: local.docs }));
          row.append(docs);
        }
        if (entry?.description) row.append(text("div", "about", entry.description));
        const variants = (local?.variants || []).map((item) => [item.command, ...item.args].join(" "));
        for (const variant of variants) row.append(text("code", "launch", variant));
        const keys = [name, id, local?.id, local?.name, local && t(local.name), local?.directory_name, local?.acp_version, launch, ...variants, ...(local?.alternate_commands || []),
          ...(entry ? [] : local.registry_ids)].join(" ").toLowerCase();
        return { row, keys, source: entry || local.registry_ids.length ? "registry" : "local", setup: !!local?.setup };
      });
      filter();
    };
    if (catalog.length) show([]);
    let entries;
    try {
      entries = await invoke("agent_registry", {});
    } catch {
      status.textContent = t("Registry unavailable. Showing the offline catalog. Use Find installed CLIs to scan this computer.");
      return;
    }
    show(entries || []);
    status.textContent = entries?.length
      ? t("Registry · {count}　Additional local commands · {local}")
        .replace("{count}", entries.length).replace("{local}", results.filter((item) => item.source === "local").length)
        + "　" + t("Use Find installed CLIs to scan this computer.")
      : t("The registry lists nothing.");
  });
  host.append(section);
}

function screenRows(head, rows) {
  const table = document.createElement("table");
  const header = document.createElement("tr");
  for (const [label, numeric] of head) {
    const cell = text("th", numeric ? "num" : null, label);
    header.append(cell);
  }
  table.append(header);
  for (const row of rows) {
    const line = document.createElement("tr");
    for (const [value, numeric] of row) {
      if (value && value.tagName) {
        const cell = text("td", numeric ? "num" : null);
        cell.append(value);
        line.append(cell);
      } else {
        line.append(text("td", numeric ? "num" : null, value));
      }
    }
    table.append(line);
  }
  return table;
}

function gauge(fraction) {
  const node = text("span", fraction < 0.2 ? "gauge low" : "gauge");
  const fill = text("i");
  fill.style.width = `${Math.round(Math.max(0, Math.min(1, fraction)) * 100)}%`;
  node.append(fill);
  return node;
}

/// Opens one of the panels over the conversation. Esc and the backdrop close it, as a dialog
/// does; the conversation underneath is never replaced.
async function openPanel(panel) {
  // Settings, setup and the sandboxes are the computer's own: here they could only be changed on
  // the wrong one.
  if (PEER && panel !== "activity" && panel !== "search") return report(t(NOT_REMOTE));
  // Setup is a dialog of its own: it is what the window asks first, not a screen over it.
  if (panel === "setup") return openSetup();
  // Activity is a page in the conversation's place, like Settings; Search is asked for and
  // dismissed as a dialog.
  if (panel === "activity") return openActivity();
  if (panel === "search") {
    state.panel = panel;
    el("panel").dataset.kind = "palette";
    el("panel-title").textContent = t("Search");
    el("panel-body").replaceChildren();
    if (!el("panel").open) el("panel").showModal();
    await drawScreen();
    return;
  }
  const page = { agents: "accounts", settings: remembered("settings-page") || "roster" }[panel] || panel;
  await openSettings(SETTINGS_PAGES.some(([p]) => p === page) ? page : "roster");
}

function closePanel() {
  if (state.panel === "activity") return closeActivity();
  state.panel = null;
  el("panel").close();
}

async function openActivity() {
  closeAssistant();
  closeIssues();
  state.panel = "activity";
  state.settings = null;
  el("settings").hidden = true;
  el("thread").hidden = true;
  el("side").hidden = true;
  el("office").hidden = true;
  el("activity-page").hidden = false;
  markPages();
  await drawScreen();
}

function closeActivity() {
  if (state.panel !== "activity") return;
  state.panel = null;
  markPages();
  el("activity-page").hidden = true;
  // Leaving returns to where it was opened from: the office, or the conversation.
  el("office").hidden = !state.office;
  el("thread").hidden = state.office;
  el("side").hidden = state.office;
}

el("activity-page-close").addEventListener("click", closeActivity);

// Settings for what wakes by itself; the drawing is `routines.js`, which this only gives the
// window's own helpers. Routines themselves are started and stopped in the assistant.
const routinesApi = () => (typeof window !== "undefined" ? window.OrochiRoutines : null);
const routinesContext = () => ({ call, t, lang: LANG, report });


// The assistant: a resident's conversation drawn as a messenger, in the conversation's place
// like Routines. The drawing is `assistant.js`; the window gives it its Markdown, its question
// card and the ways out (the full conversation, Routines).
const assistantApi = () => (typeof window !== "undefined" ? window.OrochiAssistant : null);
const assistantContext = () => ({
  call,
  t,
  lang: LANG,
  report,
  markdown,
  askCard,
  drawn: (name) => drawn(name),
  face: (agent, provider, model) => face(agent, provider, model),
  memberState: (m) => memberState(m),
  openThread: (id) => select(id),
  close: closeAssistant,
  refresh: async () => {},
  openSource: async (source) => {
    const { thread, home = "" } = el("assistant-page").dataset || {};
    if (!thread) return;
    // A file opens through the same path the Files pane uses, held to the resident's folder
    // (so it is named from there); a page only if this conversation fetched it.
    const path = home && source.target.startsWith(`${home}/`) ? source.target.slice(home.length + 1) : source.target;
    const done =
      source.kind === "web"
        ? await call("open_source", { thread, url: source.target })
        : await call("open_path", { thread, path, reveal: false });
    if (done === null) report(t("That did not open."));
  },
});

async function openAssistant() {
  // An assistant is a conversation like any other: its channel, its members and their threads
  // are the window's own. The assistant page is left for making the first one.
  const residents = (await call("residents", {})) || [];
  if (residents.length) {
    const last = remembered("orochi.assistant")[0];
    const mine = residents.find((r) => r.thread_id === last) || residents.find((r) => isBrain(r.name)) || residents[0];
    remember("orochi.assistant", [mine.thread_id]);
    await select(mine.thread_id);
    return;
  }
  closeActivity();
  closeIssues();
  closeSettings();
  leaveOffice();
  state.panel = "assistant";
  el("thread").hidden = true;
  el("side").hidden = true;
  el("assistant-page").hidden = false;
  markPages();
  const page = el("assistant-page");
  page.replaceChildren();
  assistantApi()?.drawStart(page, assistantContext());
}

function closeAssistant() {
  if (state.panel !== "assistant") return;
  state.panel = null;
  markPages();
  el("assistant-page").hidden = true;
  el("office").hidden = !state.office;
  el("thread").hidden = state.office;
  el("side").hidden = state.office;
}

el("assistant-btn")?.addEventListener("click", openAssistant);
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && state.panel === "assistant" && !el("panel").open && !el("confirm").open) {
    closeAssistant();
  }
});

// What waits on the person in the assistants (a proposal to allow, a question), on the button
// that opens them; and the moment a person was last at the window, which decides whether the
// phone is buzzed.
async function assistantBadge() {
  const [residents, routines] = await Promise.all([call("residents", {}), call("routines", {})]);
  const mine = new Set((residents || []).map((r) => r.thread_id));
  const waiting =
    (routines || []).filter((r) => r.proposed && mine.has(r.thread_id)).length +
    (residents || []).reduce((n, r) => n + (r.asking || 0), 0);
  const count = el("assistant-count");
  if (count) count.textContent = waiting ? String(waiting) : "";
}
let lastActive = 0;
const active = () => {
  if (Date.now() - lastActive < 30000) return;
  lastActive = Date.now();
  call("touch_active", {});
};
if (typeof window !== "undefined" && window.addEventListener) {
  for (const type of ["pointerdown", "keydown"]) window.addEventListener(type, active, true);
}
setInterval(assistantBadge, 15000);
assistantBadge();
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && state.panel === "activity" && !el("panel").open && !el("confirm").open) {
    closeActivity();
  }
});

el("panel-close").addEventListener("click", closePanel);
el("panel").addEventListener("close", () => {
  state.panel = null;
  el("panel").dataset.kind = "";
});
// A click on the dimmed window around the dialog dismisses it, as Esc does.
el("panel").addEventListener("click", (event) => {
  if (event.target === el("panel")) closePanel();
});

// Settings is a page in the conversation's place: a nav of its pages on the left, the page on
// the right, and the sidebar still there, so choosing a thread is how it is left as much as ×.
const SETTINGS_PAGES = [
  ["general", "General"],
  ["sep"],
  ["roster", "Agents and models"],
  ["profiles", "Execution profiles"],
  ["roles", "Agent roles"],
  ["preferences", "Preferences"],
  ["accounts", "Accounts"],
  ["insights", "Insights"],
  ["decision", "Decision model"],
  ["mcp", "MCP servers"],
  ["skills", "Skills"],
  ["plugins", "Plugins"],
  ["sandboxes", "Sandboxes"],
  ["storage", "Storage"],
  ["resources", "Resources"],
  ["mobile", "Smartphone"],
  ["computers", "Other computers"],
  ["sep"],
  ["conversations", "Conversations"],
  ["notifications", "Notifications"],
  ["routines", "Residents and routines"],
  ["sep"],
  ["setup", "Setup"],
];

async function openSettings(page, { fromMobile = false } = {}) {
  // The two phone pages are one; a window may remember the other.
  if (page === "phone") page = "mobile";
  state.settings = page;
  state.mobilePage = fromMobile;
  closeActivity();
  closeAssistant();
  closeIssues();
  if (!fromMobile) remember("settings-page", page);
  el("thread").hidden = true;
  el("side").hidden = true;
  el("office").hidden = true;
  el("settings").hidden = false;
  markPages();
  await drawSettings();
}

function closeSettings() {
  if (!state.settings) return;
  const checkSandbox = state.settings === "sandboxes";
  state.settings = null;
  el("settings-body").dataset.page = "";
  el("settings").hidden = true;
  // Leaving settings returns to where it was opened from: the office, or the conversation.
  el("office").hidden = !state.office;
  el("thread").hidden = state.office;
  el("side").hidden = state.office;
  markPages();
  if (checkSandbox) {
    if (sideSandbox) sideSandbox.next = 0;
    void refresh(true);
  }
}

el("settings-close").addEventListener("click", closeSettings);
el("mobile-btn").addEventListener("click", () => openSettings("mobile", { fromMobile: true }));
document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && state.settings && !el("panel").open && !el("confirm").open) {
    closeSettings();
  }
});

async function drawSettings() {
  const nav = el("settings-nav");
  nav.hidden = state.mobilePage;
  el("settings").dataset.surface = state.mobilePage ? "mobile" : "";
  nav.replaceChildren();
  for (const [page, label] of SETTINGS_PAGES) {
    if (page === "sep") {
      nav.append(text("div", "sep"));
      continue;
    }
    const row = document.createElement("button");
    row.type = "button";
    row.dataset.page = page;
    row.textContent = t(label);
    if (page === state.settings) row.setAttribute("aria-current", "page");
    row.addEventListener("click", () => (page === "setup" ? openSetup() : openSettings(page)));
    nav.append(row);
  }
  el("settings-title").textContent = state.mobilePage ? t("Mobile") :
    t(SETTINGS_PAGES.find(([p]) => p === state.settings)?.[1] || "Settings");
  const host = el("settings-body");
  if (["roles", "profiles"].includes(state.settings) && host.dataset.page === state.settings && host.children?.length) return;
  host.dataset.page = state.settings;
  // A key half typed into the sign-in form is not redrawn away.
  if (state.settings === "sandboxes" && state.secretTyping && host.children?.length) return;
  host.replaceChildren();
  await drawSettingsPage(state.settings, host);
}

/// One of a few, all in view: the choice that is in force is the one filled in.
function segmented(options, current, pick) {
  const group = text("div", "segmented");
  group.setAttribute("role", "radiogroup");
  for (const [value, label] of options) {
    const button = document.createElement("button");
    button.type = "button";
    button.textContent = t(label);
    button.dataset.value = String(value);
    button.setAttribute("role", "radio");
    button.setAttribute("aria-checked", String(value === current));
    button.addEventListener("click", () => {
      for (const other of group.querySelectorAll("button")) other.setAttribute("aria-checked", String(other === button));
      pick(value);
    });
    group.append(button);
  }
  return group;
}

/// How the window looks and speaks. All of it is this window's own, kept in its storage.
function drawGeneral(host) {
  const row = (label, hint, control) => {
    const box = text("div", "setting");
    const words = text("div", "setting-words");
    words.append(text("div", "setting-label", t(label)));
    if (hint) words.append(text("div", "setting-hint", t(hint)));
    box.append(words, control);
    return box;
  };
  const card = text("div", "setting-card");
  const theme = ["light", "dark"].includes(remembered("theme")) ? remembered("theme") : "system";
  card.append(row("Appearance", "Light or dark, or whichever the system is in.",
    segmented([["system", "System"], ["light", "Light"], ["dark", "Dark"]], theme, setTheme)));
  const size = Number(remembered("text-size")) || 13;
  card.append(row("Text size", "The size of everything the window says.",
    segmented([[12, "Small"], [13, "Default"], [14, "Large"], [15, "Larger"]], size, (value) => {
      remember("text-size", value);
      applyTheme();
    })));
  const lang = typeof remembered("lang") === "string" ? remembered("lang") : "system";
  card.append(row("Language", "The window opens again in the language chosen.",
    segmented([["system", "System"], ["en", "English"], ["ja", "日本語"]], lang, (value) => {
      if (value === "system") localStorage.removeItem?.("lang");
      else remember("lang", value);
      window.location?.reload?.();
    })));
  host.append(card);
  const keys = text("div", "setting-card");
  const show = document.createElement("button");
  show.type = "button";
  show.textContent = t("Show");
  show.addEventListener("click", openShortcuts);
  keys.append(row("Keyboard shortcuts", "Every key the window answers to.", show));
  host.append(keys);
}

async function drawScreen() {
  if (state.settings) return drawSettings();
  // The Issues page is GitHub's answer, read when it is asked for and not on every poll.
  if (state.panel === "assistant" || state.panel === "issues" || state.panel === "shortcuts" || state.panel === "ticket" || state.panel === "board-issues") return;
  const host = el(state.panel === "activity" ? "activity-page-body" : "panel-body");
  // The palette is typed into; redrawing it on every refresh would take the typing away.
  if (state.panel === "search" && host.children?.length) return;
  host.replaceChildren();
  if (state.panel === "activity") {
    drawActivity(host);
    return;
  }
  if (state.panel === "search") {
    drawSearch(host);
  }
}

// Settings → MCP servers, Skills, Plugins: what Orochi gives every agent it starts, whichever
// CLI it is. The pages read and write the same files the CLI does (`orochi::skills`,
// `orochi::plugins`, `[[mcp.servers]]`).
function currentRoot() {
  return state.projects.find((p) => p.threads?.some((th) => th.id === state.thread))?.root || null;
}

const MCP_STATE = {
  stdio: "Runs on this machine",
  configured: "Key in its headers",
  signed_in: "Signed in",
  stale: "Sign-in expired",
  needs_sign_in: "Needs sign-in",
  open: "No sign-in needed",
  unreachable: "Unreachable",
};
const APPROVAL = { approved: "Approved", pending: "Not decided", rejected: "Refused" };

async function drawMcp(host) {
  host.append(text("p", "caveat", t("Execution profiles can limit which servers a session gets. A remote sign-in is shared by agents using that server.")));
  const add = document.createElement("button");
  add.type = "button";
  add.className = "mcp-add";
  add.textContent = t("Add a server");
  add.addEventListener("click", () => editMcp(host, null));
  host.append(add);
  const root = currentRoot();
  const listing = await call("mcp_list", { root });
  if (!listing) return;
  if (!listing.servers.length) host.append(text("p", "empty", t("No MCP servers yet.")));
  for (const server of listing.servers) {
    const card = text("div", "card extension mcp-server");
    card.dataset.name = server.name;
    const head = text("div", "where");
    head.append(text("span", null, server.name));
    const from = server.from === "config" ? t("From the config file")
      : server.from === "plugin" ? `${t("From plugin")} ${server.owner}`
      : t("From this project's .mcp.json");
    head.append(text("span", "badge muted", from));
    if (server.by_agent) head.append(text("span", "badge by-agent", t("Added by an agent")));
    head.append(text("span", `badge state-${server.state}`, t(MCP_STATE[server.state] || server.state)));
    if (server.approval) head.append(text("span", `badge approval-${server.approval}`, t(APPROVAL[server.approval])));
    card.append(head);
    card.append(text("div", "path", server.type === "stdio" ? [server.command, ...server.args].join(" ") : server.url));
    if (server.detail) card.append(text("div", "note", server.detail));
    const actions = text("div", "actions");
    const button = (label, onClick) => {
      const b = document.createElement("button");
      b.type = "button";
      b.textContent = t(label);
      b.addEventListener("click", onClick);
      actions.append(b);
      return b;
    };
    if (server.type !== "stdio" && server.from !== "repository") {
      if (["needs_sign_in", "stale"].includes(server.state)) {
        const go = button("Sign in", async () => {
          go.disabled = true;
          report(t("Signing in in the browser…"));
          if (await did("mcp_login", { name: server.name })) report(t("Signed in"));
          await drawScreen();
        });
      }
      if (server.state === "signed_in") {
        button("Sign out", async () => {
          await call("mcp_logout", { name: server.name });
          await drawScreen();
        });
      }
    }
    if (server.from === "config") {
      button("Edit", () => editMcp(host, server.name));
      button("Remove", async () => {
        if (!(await ask({ title: t("Remove {name}?").replace("{name}", server.name), body: "", verb: t("Remove") }))) return;
        await call("mcp_remove", { name: server.name });
        await drawScreen();
      });
    }
    if (server.from === "repository") {
      for (const [label, allow] of [["Use", true], ["Don't use", false]]) {
        button(label, async () => {
          await call("mcp_decide", { root, name: server.name, digest: server.digest, allow });
          await drawScreen();
        });
      }
    }
    if (actions.children.length) card.append(actions);
    host.append(card);
  }
  for (const note of listing.notes || []) host.append(text("p", "note", note));
}

const lines = (value) => value.split("\n").map((l) => l.trim()).filter(Boolean);

async function editMcp(host, name) {
  const form = name ? await call("mcp_get", { name }) : { name: "", type: "stdio", command: "", args: [], env: [], url: "", headers: [] };
  if (!form) return;
  host.replaceChildren();
  const card = text("div", "card mcp-form");
  const input = (label, value, cls) => {
    const row = text("label", "field");
    row.append(text("span", null, t(label)));
    const box = document.createElement("input");
    box.type = "text";
    box.className = cls;
    box.spellcheck = false;
    box.value = value;
    row.append(box);
    card.append(row);
    return box;
  };
  const area = (label, value, cls) => {
    const row = text("label", "field");
    row.append(text("span", null, t(label)));
    const box = document.createElement("textarea");
    box.className = cls;
    box.rows = 3;
    box.spellcheck = false;
    box.value = value;
    row.append(box);
    card.append(row);
    return box;
  };
  const nameBox = input("Name", form.name, "mcp-name");
  const typeRow = text("label", "field");
  typeRow.append(text("span", null, t("Type")));
  const type = document.createElement("select");
  type.className = "mcp-type";
  for (const value of ["stdio", "http", "sse"]) {
    const option = document.createElement("option");
    option.value = value;
    option.textContent = value;
    type.append(option);
  }
  type.value = form.type;
  typeRow.append(type);
  card.append(typeRow);
  const command = input("Command", form.command, "mcp-command");
  const args = area("Arguments, one per line", form.args.join("\n"), "mcp-args");
  const env = area("Environment, NAME=value per line", form.env.map(([k, v]) => `${k}=${v}`).join("\n"), "mcp-env");
  const url = input("URL", form.url, "mcp-url");
  const headers = area("Headers, Name: value per line", form.headers.map(([k, v]) => `${k}: ${v}`).join("\n"), "mcp-headers");
  const shown = () => {
    const local = type.value === "stdio";
    for (const node of [command, args, env]) node.parentNode.hidden = !local;
    for (const node of [url, headers]) node.parentNode.hidden = local;
  };
  type.addEventListener("change", shown);
  shown();
  if (name) card.append(text("div", "note", t("A value shown as [redacted] is kept as it is.")));
  const actions = text("div", "actions");
  const save = document.createElement("button");
  save.type = "button";
  save.className = "primary mcp-save";
  save.textContent = t("Save");
  save.addEventListener("click", async () => {
    const pair = (line, sep) => {
      const at = line.indexOf(sep);
      return at < 0 ? [line, ""] : [line.slice(0, at).trim(), line.slice(at + 1).trim()];
    };
    const server = {
      name: nameBox.value.trim(),
      type: type.value,
      command: command.value.trim(),
      args: lines(args.value),
      env: lines(env.value).map((l) => pair(l, "=")),
      url: url.value.trim(),
      headers: lines(headers.value).map((l) => pair(l, ":")),
    };
    if (await did("mcp_save", { original: name, server })) await drawScreen();
  });
  const cancel = document.createElement("button");
  cancel.type = "button";
  cancel.textContent = t("Cancel");
  cancel.addEventListener("click", () => drawScreen());
  actions.append(save, cancel);
  card.append(actions);
  host.append(card);
}

function toggleSwitch(on, onChange) {
  const box = document.createElement("input");
  box.type = "checkbox";
  box.className = "extension-toggle";
  box.checked = on;
  box.addEventListener("change", () => onChange(box.checked));
  return box;
}

// Execution profiles are ordered. The editor saves the list it actually read so a
// second window or a CLI edit cannot be silently overwritten.
function profileButton(label, style, action) {
  const button = text("button", style, t(label));
  button.type = "button";
  button.addEventListener("click", action);
  return button;
}

function profilePreview(host, roster) {
  const card = text("div", "card profile-preview");
  const top = text("div", "where", t("Offline preview"));
  const root = text("span", "profile-root", state.cwd || state.folders[0]?.root || "");
  const pick = profileButton("Choose a folder", "profile-folder", async () => {
    const choice = await pickFolder();
    if (choice) {
      root.textContent = choice;
      invalidate();
    }
  });
  const folder = text("div", "profile-row");
  folder.append(root, pick);
  const task = text("textarea", "profile-task");
  task.rows = 2;
  task.placeholder = t("Describe a task to try with the saved profiles");
  task.setAttribute("aria-label", task.placeholder);
  const result = text("div", "profile-result");
  result.setAttribute("aria-live", "polite");
  let revision = 0;
  function invalidate() {
    revision++;
    result.replaceChildren();
  }
  task.addEventListener("input", invalidate);
  const filters = text("div", "profile-grid");
  const select = (caption, cls, parent = filters) => {
    const label = text("label", "profile-field", t(caption));
    const box = text("select", cls);
    label.append(box);
    parent.append(label);
    box.addEventListener("change", invalidate);
    return box;
  };
  const choices = (box, ids) => {
    box.replaceChildren();
    for (const id of ["", ...ids]) {
      const option = text("option", null, id || t("Automatic"));
      option.value = id;
      box.append(option);
    }
    box.value = "";
  };
  const enabled = (roster?.agents || []).filter((a) => a.enabled && !a.routing_only);
  const agent = select("Agent ID", "preview-agent");
  const model = select("Model ID", "preview-model");
  const axes = text("div", "profile-grid preview-axes");
  const reasoning = select("Reasoning effort", "preview-reasoning", axes);
  const mode = select("Session mode", "preview-mode", axes);
  const seatLabel = text("label", "profile-check");
  const read = text("input", "preview-read-only");
  read.type = "checkbox";
  const known = () => enabled.find((a) => a.id === agent.value)?.known || [];
  const updateAxes = () => {
    const current = known().find((m) => m.id === model.value);
    choices(reasoning, current?.reasoning || []);
    choices(mode, current?.modes || []);
    reasoning.disabled = !current?.reasoning?.length;
    mode.disabled = read.checked || !current?.modes?.length;
    axes.hidden = !current?.reasoning?.length && !current?.modes?.length;
  };
  choices(agent, enabled.map((a) => a.id));
  const updateModels = () => {
    const ids = known().filter((m) => m.chosen).map((m) => m.id);
    choices(model, ids);
    model.disabled = !ids.length;
    updateAxes();
  };
  agent.addEventListener("change", updateModels);
  model.addEventListener("change", updateAxes);
  updateModels();
  read.addEventListener("change", () => {
    invalidate();
    mode.disabled = read.checked || !known().find((m) => m.id === model.value)?.modes?.length;
  });
  seatLabel.append(read, text("span", null, t("Preview a read-only seat")));
  const run = profileButton("Preview route", "profile-run", async () => {
    const request = {
      root: root.textContent, task: task.value.trim(),
      agent: agent.value || null, model: model.value || null, read_only: !!read.checked,
      reasoning: reasoning.value || null, mode: mode.disabled ? null : mode.value || null,
    };
    const submitted = revision;
    result.replaceChildren();
    if (!request.root || !request.task) {
      result.append(text("div", "note", t("Choose a folder and enter a task.")));
      return;
    }
    run.disabled = true;
    try {
      const plan = await invoke("preview_profile", { request });
      if (submitted !== revision) return;
      const best = plan.candidates[0];
      const info = plan.execution;
      const line = (label, list) => {
        const row = text("div", "profile-detail");
        row.append(text("span", "note", t(label)), text("span", null, list.join(", ") || t("None")));
        result.append(row);
      };
      const route = (c) => [c.agent, c.model, c.reasoning_level, c.mode].filter(Boolean).join(" / ");
      result.append(text("strong", "profile-choice", route(best)));
      const descriptor = plan.descriptor;
      if (descriptor) line("Task classification", [descriptor.task_type, descriptor.language, t(descriptor.complexity)]);
      line("Matched profiles", info.profiles);
      line("Skills", info.skills);
      line("MCP servers", info.mcp);
      if (info.skipped_mcp.length) line("Skipped servers", info.skipped_mcp);
      if (plan.profile_blocks?.length) line("Unmet profile requirements", plan.profile_blocks);
      line("Hooks", info.hooks.map((event) => t(event === "before_prompt" ? "Before prompt" : "After prompt")));
      if (info.sandboxed && info.hooks.length) result.append(text("div", "note error",
        t("Hooks cannot run inside a sandbox. A before hook will block the request.")));
      if (plan.candidates.length > 1) line("Other eligible routes", plan.candidates.slice(1, 4).map(route));
      if (plan.discovery_failures?.length) {
        line("Agents without saved capabilities", plan.discovery_failures.map((f) => f.agent));
      }
      if (info.system_prompt_chars) line("System instructions", [
        String(info.system_prompt_chars) + " " + t("characters"),
        t(info.native_system_prompt ? "Native append" : "Prompt preamble"),
      ]);
      result.append(text("div", "note", t("Capabilities saved") + " " + new Date(plan.cached_at * 1000).toLocaleString()));
    } catch (error) {
      const reason = String(error);
      if (submitted !== revision) return;
      result.append(text("div", "note error", reason.includes("no saved ACP capabilities")
        ? t("No saved capabilities for this selection. Run orochi agents --discover before previewing.")
        : reason));
    } finally {
      run.disabled = false;
      if (submitted === revision) result.scrollIntoView?.({ block: "nearest" });
    }
  });
  const actions = text("div", "profile-row");
  actions.append(text("span", "note", t("Uses saved capabilities. No agent, model or hook runs.")), run);
  card.append(top, folder, filters, axes, seatLabel, task, actions, result);
  host.append(card);
}

async function drawProfiles(host) {
  const [profiles, roster] = await Promise.all([call("execution_profiles", {}), call("roster", {})]);
  if (state.settings !== "profiles") return;
  host.replaceChildren();
  const reload = () => drawProfiles(host);
  if (!profiles) {
    host.append(profileButton("Reload profiles", "profile-reload", reload));
    return;
  }
  let saving = false;
  const persist = async (next, error) => {
    if (saving) return false;
    saving = true;
    error.textContent = "";
    try {
      await invoke("save_execution_profiles", { expected: profiles, profiles: next });
      await reload();
      return true;
    } catch (reason) {
      error.textContent = String(reason);
      return false;
    } finally {
      saving = false;
    }
  };
  const edit = (index) => {
    host.replaceChildren();
    profileEditor(host, profiles, index, persist, reload, roster);
    host.scrollTop = 0;
  };
  const actions = text("div", "actions");
  const create = profileButton("New profile", "primary profile-new", () => edit(profiles.length));
  actions.append(create, profileButton("Reload profiles", "profile-reload", reload));
  host.append(text("p", "caveat", t("Profiles apply in order. Matching tool lists intersect. The last matching effort wins.")), actions);
  const error = text("div", "note error");
  error.setAttribute("role", "alert");
  host.append(error);
  if (!profiles.length) host.append(text("p", "empty", t("No profiles yet. You can preview the current defaults below.")));
  profiles.forEach((p, i) => {
    const card = text("div", "card extension profile-card");
    const row = text("div", "where");
    const toggle = toggleSwitch(!p.disabled, async (enabled) => {
      toggle.disabled = true;
      const next = profiles.slice();
      next[i] = { ...p, disabled: !enabled };
      if (!(await persist(next, error))) {
        toggle.checked = !p.disabled;
        toggle.disabled = false;
      }
    });
    toggle.setAttribute("aria-label", p.name);
    row.append(toggle, text("strong", "profile-name", p.name));
    if (p.prefer) row.append(text("span", "badge", t("Preferred")));
    if (p.effort) row.append(text("span", "badge", t(p.effort)));
    if (p.reasoning) row.append(text("span", "badge", p.reasoning));
    const move = (index) => {
      const next = profiles.slice();
      [next[i], next[index]] = [next[index], next[i]];
      return persist(next, error);
    };
    const up = profileButton("↑", "profile-up", () => move(i - 1));
    const down = profileButton("↓", "profile-down", () => move(i + 1));
    up.disabled = i === 0;
    down.disabled = i === profiles.length - 1;
    up.setAttribute("aria-label", t("Move up") + " " + p.name);
    down.setAttribute("aria-label", t("Move down") + " " + p.name);
    row.append(up, down, profileButton("Edit", "profile-edit", () => edit(i)));
    const summary = [
      ...p.agents, ...p.models, ...p.tasks, ...p.languages, ...p.complexities.map(t),
      p.read_only == null ? "" : t(p.read_only ? "Read-only seats" : "Other seats"),
    ].filter(Boolean);
    card.append(row, text("div", "note", summary.join(" · ") || t("All routes")));
    const scopes = [];
    if (p.skills != null) scopes.push(t("Skills") + " " + (p.skills.join(", ") || t("None")));
    if (p.mcp != null) scopes.push("MCP " + (p.mcp.join(", ") || t("None")));
    if (p.require_mcp.length) scopes.push(t("Required MCP servers") + " " + p.require_mcp.join(", "));
    if (p.system_prompt) scopes.push(t("System instructions"));
    if (p.hooks.length) scopes.push(t("Hooks") + " " + p.hooks.length);
    if (scopes.length) card.append(text("div", "note", scopes.join(" · ")));
    host.append(card);
  });
  profilePreview(host, roster);
}

function profileEditor(host, profiles, index, persist, cancel, roster) {
  const original = profiles[index] || {};
  const card = text("div", "card profile-form");
  host.append(card);
  const section = (caption) => {
    card.append(text("h3", null, t(caption)));
    const grid = text("div", "profile-grid");
    card.append(grid);
    return grid;
  };
  function field(parent, caption, key, control, value) {
    const label = text("label", "profile-field");
    label.append(text("span", null, t(caption)), control);
    control.className = "profile-" + key;
    control.value = value ?? "";
    parent.append(label);
    return control;
  }
  function input(parent, caption, key, value, hint) {
    const box = document.createElement("input");
    box.type = "text";
    box.spellcheck = false;
    box.placeholder = hint || "";
    return field(parent, caption, key, box, value);
  }
  function dropdown(parent, caption, key, selected, choices) {
    const select = document.createElement("select");
    for (const [value, label] of choices) {
      const option = text("option", null, t(label));
      option.value = value;
      select.append(option);
    }
    return field(parent, caption, key, select, selected);
  }
  const check = (parent, caption, key, value) => {
    const label = text("label", "profile-check");
    const box = document.createElement("input");
    box.type = "checkbox";
    box.className = "profile-" + key;
    box.checked = !!value;
    label.append(box, text("span", null, t(caption)));
    parent.append(label);
    return box;
  };
  const list = (parent, caption, key, hint) => {
    const source = original[key] || [];
    const box = input(parent, caption, key, source.join(", "), hint);
    return () => box.value === source.join(", ") ? source : box.value.split(",").map((x) => x.trim()).filter(Boolean);
  };
  const name = input(card, "Name", "name", original.name, t("e.g. API review"));
  const matches = section("Match routes");
  const agents = list(matches, "Agent IDs", "agents", "codex, claude");
  const models = list(matches, "Model IDs", "models", "gpt-*, claude-*");
  const tasks = list(matches, "Task types", "tasks", "review, implementation");
  const languages = list(matches, "Languages", "languages", "rust, python");
  const complexities = list(matches, "Task complexity", "complexities", "simple, normal, complex, extreme");
  const read = dropdown(matches, "Seat", "seat", String(original.read_only ?? ""), [
    ["", "Any seat"], ["true", "Read-only seats"], ["false", "Other seats"],
  ]);
  card.append(text("div", "note", t("Separate values with commas. Empty filters match all. Use * in names. Complexity accepts the four levels shown.")));
  const route = section("Routing");
  const effort = dropdown(route, "Reasoning effort", "effort", original.reasoning ? "exact" : original.effort, [
    ["", "Inherit"], ...["simple", "normal", "complex", "extreme"].map((level) => [level, level]),
    ["exact", "Exact adapter value"],
  ]);
  const prefer = check(route, "Prefer matching routes", "prefer", original.prefer);
  const exact = text("div", "profile-exact");
  const reasoning = input(exact, "Required reasoning value", "reasoning", original.reasoning, "xhigh");
  const levels = document.createElement("datalist");
  levels.id = "profile-reasoning-values";
  for (const value of new Set((roster?.agents || []).flatMap((a) =>
    (a.known || []).flatMap((m) => m.reasoning || [])))) {
    const option = document.createElement("option");
    option.value = value;
    levels.append(option);
  }
  reasoning.setAttribute("list", levels.id);
  exact.append(levels, text("div", "note", t("Only models offering this exact value can be selected. Use the agent and model filters to limit this rule.")));
  const showExact = () => { exact.hidden = effort.value !== "exact"; };
  showExact();
  effort.addEventListener("change", showExact);
  card.append(exact);
  const tools = section("Tools");
  function allow(caption, key, hint) {
    const before = original[key];
    const mode = dropdown(tools, caption, key + "-mode", before == null ? "inherit" : before.length ? "select" : "none", [
      ["inherit", "Inherit"], ["select", "Only selected"], ["none", "None"],
    ]);
    const names = list(tools, caption + " · " + t("Names"), key, hint);
    const box = tools.querySelectorAll(".profile-" + key)[0];
    const update = () => { box.disabled = mode.value !== "select"; };
    update();
    mode.addEventListener("change", update);
    return () => {
      if (mode.value === "inherit") return null;
      if (mode.value === "none") return [];
      if (!names().length) throw new Error(t("Enter names for each selected list."));
      return names();
    };
  }
  const skills = allow(t("Skills"), "skills", "review*, docs");
  const mcp = allow(t("MCP servers"), "mcp", "docs, search-*");
  const required = list(card, "Required MCP servers", "require_mcp", "docs");
  const instructions = field(card, "System instructions", "instructions", document.createElement("textarea"), original.system_prompt);
  instructions.rows = 4;
  card.append(text("div", "note", t("Orochi appends these instructions through the adapter when supported. Other agents receive a prompt preamble.")));
  const hooks = [];
  card.append(text("h3", null, t("Hooks")));
  card.append(text("div", "note", t("Use trusted local commands. Before hooks can stop dispatch or add context. After hooks report the result.")));
  const hookList = text("div", "profile-hooks");
  card.append(hookList);
  function addHook(hook = {}) {
    const panel = text("div", "profile-hook");
    const grid = text("div", "profile-grid");
    panel.append(grid);
    const event = dropdown(grid, "Event", "event", hook.event || "before_prompt", [
      ["before_prompt", "Before prompt"], ["after_prompt", "After prompt"],
    ]);
    const seconds = input(grid, "Timeout in seconds", "timeout", hook.timeout_secs ?? 10);
    seconds.type = "number";
    seconds.min = "1";
    seconds.max = "300";
    const command = input(panel, "Command", "command", hook.command, t("Executable name or absolute path"));
    const args = input(panel, "Arguments as a JSON array", "args", JSON.stringify(hook.args || []));
    const include = check(panel, "Send task text to this hook", "include", hook.include_task);
    const collect = () => {
      const values = JSON.parse(args.value || "[]");
      if (!Array.isArray(values) || !values.every((v) => typeof v === "string")) {
        throw new Error(t("Hook arguments must be an array of strings."));
      }
      return { event: event.value, command: command.value.trim(), args: values, include_task: include.checked, timeout_secs: Number(seconds.value) };
    };
    hooks.push(collect);
    panel.append(profileButton("Remove hook", "profile-unhook", () => {
      hooks.splice(hooks.indexOf(collect), 1);
      panel.remove();
    }));
    hookList.append(panel);
  }
  for (const hook of original.hooks || []) addHook(hook);
  card.append(profileButton("Add hook", "profile-add-hook", () => addHook()));
  const error = text("div", "note error");
  error.setAttribute("role", "alert");
  const actions = text("div", "profile-row");
  const save = profileButton("Save profile", "primary profile-save", async () => {
    save.disabled = true;
    try {
      const next = profiles.slice();
      const native = effort.value === "exact";
      if (native && !reasoning.value.trim()) throw new Error(t("Enter a reasoning value."));
      next[index] = {
        name: name.value.trim(), disabled: !!original.disabled,
        agents: agents(), models: models(), tasks: tasks(), languages: languages(), complexities: complexities(),
        read_only: read.value === "" ? null : read.value === "true",
        prefer: prefer.checked, effort: native ? null : effort.value || null,
        reasoning: native ? reasoning.value.trim() : null,
        skills: skills(), mcp: mcp(), require_mcp: required(),
        system_prompt: instructions.value, hooks: hooks.map((read) => read()),
      };
      await persist(next, error);
    } catch (reason) {
      error.textContent = String(reason);
    } finally {
      save.disabled = false;
    }
  });
  actions.append(save, profileButton("Cancel", "profile-cancel", cancel));
  if (index < profiles.length) {
    const remove = profileButton("Remove", "profile-remove", () => {
      if (remove.dataset.sure !== "yes") {
        remove.dataset.sure = "yes";
        remove.textContent = t("Remove this profile?");
        return;
      }
      return persist(profiles.filter((_, i) => i !== index), error);
    });
    actions.append(remove);
  }
  card.append(error, actions);
  name.focus?.();
}

async function drawExtensions(host, page) {
  const found = await call("extensions", {});
  if (!found) return;
  host.append(text("p", "caveat", t(page === "skills"
    ? "Execution profiles can narrow the skill list. Agents read a skill file when the work calls for it."
    : "Execution profiles can filter plugin skills, commands and MCP servers. Configure local hooks separately in a profile.")));
  const machine = text("label", "card machine");
  machine.append(toggleSwitch(found.machine, async (on) => {
    await call("extensions_machine", { on });
    await drawScreen();
  }));
  const words = text("span");
  words.append(text("div", "where", t("Use what this machine's CLIs have")));
  words.append(text("div", "note", t("Skills in ~/.claude/skills, ~/.codex/skills and ~/.agents/skills, and the plugins Claude Code has installed.")));
  machine.append(words);
  host.append(machine);
  const actions = text("div", "actions");
  const button = (label, cls, onClick) => {
    const b = document.createElement("button");
    b.type = "button";
    b.className = cls;
    b.textContent = t(label);
    b.addEventListener("click", onClick);
    actions.append(b);
    return b;
  };
  if (page === "skills") {
    button("Add a skill folder", "skill-add", async () => {
      const path = await pickFolder();
      if (path && (await call("skill_add", { path }))) await drawScreen();
    });
    button("Write a skill", "skill-write", () => writeSkill(host));
  } else {
    button("Install a plugin", "plugin-install", () => installPlugin(host));
  }
  host.append(actions);
  const items = page === "skills" ? found.skills : found.plugins;
  if (!items.length) host.append(text("p", "empty", t(page === "skills" ? "No skills yet." : "No plugins yet.")));
  for (const item of items) {
    const card = text("div", `card extension ${page === "skills" ? "skill" : "plugin"}`);
    card.dataset.id = item.id;
    const head = text("div", "where");
    head.append(toggleSwitch(item.enabled, async (on) => {
      await call("extension_toggle", { id: page === "skills" ? item.id : `plugin:${item.id}`, on });
      await drawScreen();
    }));
    head.append(text("span", null, item.name));
    if (item.kind === "command") head.append(text("span", "badge muted", t("command")));
    if (item.version) head.append(text("span", "badge muted", item.version));
    head.append(text("span", "badge muted", item.origin));
    if (item.origin === "orochi" && found.by_agent?.includes(`${page === "skills" ? "skill" : "plugin"}:${item.name}`)) {
      head.append(text("span", "badge by-agent", t("Added by an agent")));
    }
    card.append(head);
    if (item.description) card.append(text("div", "note", item.description));
    if (page === "plugins") {
      const parts = [];
      const skills = item.skills.filter((s) => s.kind === "skill").length;
      const commands = item.skills.length - skills;
      if (skills) parts.push(`${t("Skills")} ${skills}`);
      if (commands) parts.push(`${t("command")} ${commands}`);
      if (item.servers.length) parts.push(`MCP ${item.servers.map((s) => s.name).join(", ")}`);
      if (parts.length) card.append(text("div", "path", parts.join(" · ")));
      if (item.left_out.length) card.append(text("div", "note", `${t("Left out")}: ${item.left_out.join(", ")}`));
    } else {
      card.append(text("div", "path", item.path));
    }
    if (item.origin === "orochi") {
      const remove = document.createElement("button");
      remove.type = "button";
      remove.className = "extension-remove";
      remove.textContent = t("Remove");
      remove.addEventListener("click", async () => {
        if (!(await ask({ title: t("Remove {name}?").replace("{name}", item.name), body: "", verb: t("Remove") }))) return;
        const name = page === "skills" ? item.name : item.root.split("/").pop();
        await call(page === "skills" ? "skill_remove" : "plugin_remove", { name });
        await drawScreen();
      });
      card.append(remove);
    }
    host.append(card);
  }
}

function writeSkill(host) {
  host.replaceChildren();
  const card = text("div", "card skill-form");
  const field = (label, node) => {
    const row = text("label", "field");
    row.append(text("span", null, t(label)), node);
    card.append(row);
    return node;
  };
  const name = field("Name", Object.assign(document.createElement("input"), { type: "text", className: "skill-name" }));
  const description = field("When to use it", Object.assign(document.createElement("input"), { type: "text", className: "skill-description" }));
  const body = field("Instructions", Object.assign(document.createElement("textarea"), { rows: 10, className: "skill-body" }));
  const actions = text("div", "actions");
  const save = Object.assign(document.createElement("button"), { type: "button", className: "primary skill-save", textContent: t("Save") });
  save.addEventListener("click", async () => {
    if (await call("skill_create", { name: name.value.trim(), description: description.value, body: body.value })) await drawScreen();
  });
  const cancel = Object.assign(document.createElement("button"), { type: "button", textContent: t("Cancel") });
  cancel.addEventListener("click", () => drawScreen());
  actions.append(save, cancel);
  card.append(actions);
  host.append(card);
}

function installPlugin(host) {
  host.replaceChildren();
  const card = text("div", "card plugin-form");
  const source = Object.assign(document.createElement("input"), { type: "text", className: "plugin-source", spellcheck: false });
  source.placeholder = t("A folder, a Git address, or owner/repo on GitHub");
  const row = text("div", "template");
  const browse = Object.assign(document.createElement("button"), { type: "button", textContent: t("Choose a folder") });
  browse.addEventListener("click", async () => {
    const path = await pickFolder();
    if (path) source.value = path;
  });
  row.append(source, browse);
  card.append(row);
  const offers = text("div", "offers");
  card.append(offers);
  const actions = text("div", "actions");
  const go = Object.assign(document.createElement("button"), { type: "button", className: "primary plugin-go", textContent: t("Install") });
  const install = async (plugin) => {
    go.disabled = true;
    report(t("Installing…"));
    const outcome = await call("plugin_install", { source: source.value.trim(), plugin });
    go.disabled = false;
    if (!outcome) return;
    if (outcome.kind === "installed") {
      report("");
      await drawScreen();
      return;
    }
    offers.replaceChildren(text("div", "where", t("Which plugin?")));
    for (const offer of outcome.offers) {
      const choice = Object.assign(document.createElement("button"), { type: "button", className: "offer" });
      choice.dataset.name = offer.name;
      choice.append(text("span", null, offer.name));
      if (offer.description) choice.append(text("span", "note", offer.description));
      choice.addEventListener("click", () => install(offer.name));
      offers.append(choice);
    }
  };
  go.addEventListener("click", () => install(null));
  const cancel = Object.assign(document.createElement("button"), { type: "button", textContent: t("Cancel") });
  cancel.addEventListener("click", () => drawScreen());
  actions.append(go, cancel);
  card.append(actions);
  host.append(card);
}

// Storage: where the big things go. Each row is one place (`orochi places`), with where it is,
// what is free there, and a folder picker; nothing already there is moved, and the page says so.
const STORAGE_PLACES = {
  worktrees: ["Helpers' worktrees", "Each conversation's writing helpers work in worktrees here. Ones already open stay where they are."],
  models: ["Decision model downloads", "llama.cpp and a decision model run on this machine are downloaded here. One downloaded elsewhere is downloaded again when it is next used."],
  vm: ["Sandbox VM", "The Lima VM that runs Incus, with every sandbox's disk. A VM already made stays where it is; the new place starts without one."],
};

async function drawStorage(host) {
  const places = (await call("places", {})) || [];
  for (const place of places) {
    const [title, about] = STORAGE_PLACES[place.which] || [place.which, ""];
    const card = text("div", "card storage");
    card.dataset.which = place.which;
    card.append(text("div", "where", t(title)));
    if (place.variables?.length) {
      // A template, typed: the variables are filled in per repository.
      const row = text("div", "template");
      const input = document.createElement("input");
      input.type = "text";
      input.className = "place-template";
      input.spellcheck = false;
      input.value = place.configured || "";
      input.placeholder = place.default;
      const save = document.createElement("button");
      save.type = "button";
      save.textContent = t("Save");
      save.addEventListener("click", () => setPlace(place, input.value.trim() || null));
      input.addEventListener("keydown", (event) => {
        if (event.key === "Enter") setPlace(place, input.value.trim() || null);
      });
      row.append(input, save);
      card.append(row);
      if (!place.configured) card.append(text("div", "note", `${t("Default")}: ${place.default}`));
      const help = text("div", "variables");
      for (const [name, about] of [
        ["{repository}", t("the repository's path")],
        ["{name}", t("its folder name")],
        ["{hash}", t("a short digest of its path")],
      ]) {
        const item = text("span", "variable");
        item.append(text("code", null, name), text("span", null, about));
        help.append(item);
      }
      card.append(help);
      card.append(text("div", "note", t("A folder naming no variable gets {name}-{hash} added, so two repositories never share one.")));
    } else {
      const path = text("div", "path");
      path.append(text("span", null, place.configured || place.default));
      if (!place.configured) path.append(text("span", "badge muted", t("default")));
      card.append(path);
    }
    const facts = [];
    if (place.free_gb !== null && place.free_gb !== undefined) facts.push(t("{n} GB free").replace("{n}", place.free_gb));
    if (place.used_bytes) facts.push(t("{n} GB used").replace("{n}", (place.used_bytes / 1e9).toFixed(1)));
    if (place.vm) facts.push(t("VM: {state}").replace("{state}", place.vm));
    if (!place.applies) facts.push(t("not used with this sandbox client"));
    if (facts.length) card.append(text("div", "note", facts.join(" · ")));
    card.append(text("p", "caveat", t(about)));
    const buttons = text("div", "row");
    const change = document.createElement("button");
    change.type = "button";
    change.textContent = t("Choose a folder…");
    change.disabled = !place.applies;
    change.addEventListener("click", async () => {
      const chosen = await pickFolder();
      if (!chosen) return;
      // For worktrees a folder is the start of a template: one folder per repository inside it.
      await setPlace(place, place.variables?.length ? `${chosen}/{name}` : chosen);
    });
    buttons.append(change);
    if (place.configured) {
      const reset = document.createElement("button");
      reset.type = "button";
      reset.textContent = t("Use the default");
      reset.addEventListener("click", () => setPlace(place, null));
      buttons.append(reset);
    }
    card.append(buttons);
    host.append(card);
  }
}

// Resources: what Orochi and its agents hold of this computer (`orochi resources`), when each
// ends by itself, and a press that ends it now.
const HELD_KINDS = {
  agent: "Agent", model: "Decision model", browser: "Browser", process: "Left running by an agent",
  app: "App an agent opened", simulator: "Simulator",
};
const ROOMS = {
  plenty: "There is room to spare.",
  tight: "Memory is getting short, so what nobody uses is ended sooner.",
  short: "Memory is almost used up. What nobody uses is ended at once, and agents are started one at a time.",
};
const sizeOf = (bytes) => (bytes >= 2 ** 30 ? `${(bytes / 2 ** 30).toFixed(1)} GB` : `${Math.round(bytes / 2 ** 20)} MB`);

async function drawResources(host) {
  const now = await call("resources", {});
  if (!now) return;
  const machine = now.machine;
  if (machine) {
    const card = text("div", "card storage computer-room");
    card.append(text("div", "where", t("This computer")));
    const facts = [
      t("{n}% of {total} memory free").replace("{n}", machine.free_percent).replace("{total}", sizeOf(machine.total)),
      t("{n} moved to disk").replace("{n}", sizeOf(machine.swap)),
      t("processor load {n}%").replace("{n}", machine.load_percent),
    ];
    if (machine.gpu_percent !== null) facts.push(t("graphics {n}%").replace("{n}", machine.gpu_percent));
    card.append(text("div", "note", facts.join(" · ")), text("p", "caveat", t(ROOMS[now.room])));
    host.append(card);
  }
  if (!now.held.length) host.append(text("p", "empty", t("Orochi holds nothing right now.")));
  const titles = new Map(state.projects.flatMap((project) => project.threads).map((thread) => [thread.id, thread.title]));
  for (const held of now.held) {
    const card = text("div", "card storage held");
    card.dataset.kind = held.kind;
    card.append(text("div", "where", `${t(HELD_KINDS[held.kind] || held.kind)} · ${held.name}`));
    const facts = [sizeOf(held.bytes), t("processor {n}%").replace("{n}", held.cpu_percent)];
    if (held.ports.length) facts.push(t("port {n}").replace("{n}", held.ports.join(", ")));
    if (held.ends_in !== null) facts.push(t("ends in {n} min if nobody uses it").replace("{n}", Math.ceil(held.ends_in / 60)));
    card.append(text("div", "note", facts.join(" · ")));
    const row = text("div", "row");
    if (titles.has(held.thread)) {
      const open = text("button", null, titles.get(held.thread) || t("New conversation"));
      open.type = "button";
      open.addEventListener("click", () => openThread(held.thread));
      row.append(open);
    }
    if (held.id) {
      const stop = text("button", null, t(held.kind === "app" ? "Quit" : "Stop"));
      stop.type = "button";
      stop.addEventListener("click", async () => {
        stop.disabled = true;
        const failed = await invoke("stop_resource", { id: held.id }).then(() => null, String);
        if (failed) report(failed);
        if (state.settings === "resources") await drawScreen();
      });
      row.append(stop);
    }
    if (row.childNodes.length) card.append(row);
    host.append(card);
  }
  host.append(text("p", "caveat", t("An app an agent opened is never closed by Orochi itself, since it may hold work that is not saved. Quit asks it to close as its own menu does.")));
}

/// Moving the VM's home while a VM exists is refused by the core unless asked twice: the VM
/// stays where it is and the new place starts without one.
async function setPlace(place, path) {
  let force = false;
  if (place.which === "vm" && place.vm && !(await ask({ title: t("Move the sandbox's home?"), body: t("The sandbox VM stays where it is, and a new one will be made in the new place when a sandbox is next needed. Continue?"), verb: t("Move") }))) return;
  if (place.which === "vm" && place.vm) force = true;
  const done = await call("set_place", { which: place.which, path, force });
  if (done !== undefined) report(t("Saved. It applies from the next run."));
  await drawScreen();
}

// Mobile: the phone's door (`docs/mobile-remote-design.md`). Off until switched on here; the QR
// carries a single-use code, and a phone that has paired is listed and can be signed out.
const PAIRING_MS = 5 * 60 * 1000;

// Configure a store once its listing is public. Keep in sync with storeUrls in site/site.js.
const MOBILE_STORES = [
  { platform: "iPhone / iPad", store: "App Store", url: "" },
  { platform: "Android", store: "Google Play", url: "" },
];

function drawMobileDownloads(host) {
  const card = text("section", "card mobile-downloads");
  card.append(text("h3", null, t("Download Orochi Mobile")));
  const stores = text("div", "mobile-store-links");
  for (const { platform, store, url } of MOBILE_STORES) {
    const item = text("div", "mobile-store");
    const link = text("button", "mobile-store-button");
    link.type = "button";
    link.disabled = !url;
    link.append(drawn("download"), text("span", null, store));
    if (url) link.addEventListener("click", () => call("open_web", { url }));
    item.append(text("span", "mobile-platform", platform), link);
    if (!url) item.append(text("span", "note", t("Coming soon")));
    stores.append(item);
  }
  card.append(stores);
  host.append(card);
}

async function drawMobile(host) {
  const standalone = state.mobilePage;
  drawMobileDownloads(host);
  const status = await call("remote_status", {});
  if (!status) return;
  const devices = (await call("remote_devices", {})) || [];
  // A phone that paired used the code up: the QR is not shown again for it.
  if (state.remotePairing && devices.length > (state.remotePairing.devices ?? 0)) state.remotePairing = null;
  if (state.remotePairing && state.remotePairing.expires_at <= Date.now()) state.remotePairing = null;
  if (!status.running) state.remotePairing = null;

  const card = text("div", "card mobile-status");
  card.dataset.name = "mobile-status";
  const options = standalone ? text("div", "card mobile-options") : card;
  if (standalone) {
    card.append(text("h3", null, t("Connect your phone")));
    card.append(text("p", "note", t("Connect both devices to the same Tailscale network, then scan the pairing QR code in Orochi Mobile.")));
    options.append(text("h3", null, t("Mobile connection settings")));
  }
  const on = document.createElement("input");
  on.type = "checkbox";
  on.checked = status.enabled;
  on.addEventListener("change", async () => {
    on.disabled = true;
    state.remotePairing = null;
    await call(on.checked ? "remote_enable" : "remote_disable", {});
    await drawScreen();
  });
  const label = document.createElement("label");
  label.className = "row";
  label.append(on, text("span", null, t("Allow a phone or another computer to connect over Tailscale")));
  card.append(label);
  if (status.login_supported) {
    const login = document.createElement("input");
    login.type = "checkbox";
    login.checked = status.login_enabled;
    login.addEventListener("change", async () => {
      login.disabled = true;
      state.remotePairing = null;
      await call("remote_set_login", { enabled: login.checked });
      await drawScreen();
    });
    const loginLabel = document.createElement("label");
    loginLabel.className = "row";
    loginLabel.append(login, text("span", null, t("Start mobile server at login")));
    options.append(loginLabel);
    options.append(text("p", "note", t("After you log in to this Mac, paired phones can connect over Tailscale while the Orochi window is closed.")));
  }
  const shell = document.createElement("input");
  shell.type = "checkbox";
  shell.checked = status.terminal_enabled !== false;
  shell.addEventListener("change", async () => {
    shell.disabled = true;
    await call("remote_set_terminal", { enabled: shell.checked });
    await drawScreen();
  });
  const shellLabel = document.createElement("label");
  shellLabel.className = "row";
  shellLabel.dataset.name = "mobile-terminal";
  shellLabel.append(shell, text("span", null, t("Let a paired phone open a terminal")));
  options.append(shellLabel);
  options.append(text("p", "note", t("A phone's terminal is a shell on this Mac in the conversation's folder, as the window's terminal tab is. Turning this off ends any a phone has open.")));
  card.append(
    text(
      "div",
      "note",
      status.running
        ? `${t("Listening on")} ${status.address} · ${status.name}`
        : status.enabled
          ? t("Not running.")
          : t("Off. Nothing is listening."),
    ),
  );
  // The name the phone shows for this desktop: the host name without its domain until chosen.
  const nameRow = text("div", "row mobile-name");
  nameRow.dataset.name = "mobile-name";
  const nameLabel = text("label", null);
  nameLabel.append(text("span", null, `${t("Name shown on the phone")} `));
  const nameInput = document.createElement("input");
  nameInput.type = "text";
  nameInput.className = "mobile-name-input";
  nameInput.maxLength = 40;
  nameInput.value = status.name || "";
  nameInput.placeholder = status.default_name || "";
  nameLabel.append(nameInput);
  const nameSave = document.createElement("button");
  nameSave.type = "button";
  nameSave.textContent = t("Save");
  nameSave.addEventListener("click", async () => {
    const done = await call("remote_set_name", { name: nameInput.value });
    if (done) await drawScreen();
  });
  nameRow.append(nameLabel, nameSave);
  options.append(nameRow);
  // Where a phone's "clone a repository" puts it; unset, it cannot, and nothing else is written.
  const cloneRow = text("div", "row mobile-clone");
  cloneRow.dataset.name = "mobile-clone";
  cloneRow.append(text("span", null, `${t("Clone folder for the phone")} `));
  cloneRow.append(
    text("span", "path", status.clone_dir || t("Not chosen: a phone cannot clone a repository.")),
  );
  const cloneChoose = document.createElement("button");
  cloneChoose.type = "button";
  cloneChoose.textContent = t("Choose…");
  cloneChoose.addEventListener("click", async () => {
    const chosen = await pickFolder();
    if (!chosen) return;
    const done = await call("remote_set_clone_dir", { path: chosen });
    if (done) await drawScreen();
  });
  cloneRow.append(cloneChoose);
  if (status.clone_dir) {
    const cloneClear = document.createElement("button");
    cloneClear.type = "button";
    cloneClear.textContent = t("Clear");
    cloneClear.addEventListener("click", async () => {
      const done = await call("remote_set_clone_dir", { path: "" });
      if (done) await drawScreen();
    });
    cloneRow.append(cloneClear);
  }
  options.append(cloneRow);
  if (status.id) options.append(text("div", "note machine-id", `${t("Machine id")} ${status.id}`));
  if (status.error) card.append(text("div", "note error", status.error));
  card.append(
    text(
      "p",
      "caveat",
      t("Phones connect through private Tailscale HTTPS and pair with a one-time code."),
    ),
  );
  host.append(card);

  if (status.login_enabled && status.enabled && !status.running) {
    const check = async () => {
      if (state.settings !== "mobile" || !card.isConnected) return;
      const current = await call("remote_status", {});
      if (!card.isConnected) return;
      if (current?.running) await drawScreen();
      else setTimeout(check, 3000);
    };
    setTimeout(check, 3000);
  }

  if (status.running) {
    const pair = text("div", "card mobile-pair");
    pair.dataset.name = "mobile-pair";
    pair.append(text("div", "where", t("Pair a phone")));
    const setup = document.createElement("details");
    setup.append(text("summary", null, t("Set up private HTTPS")));
    setup.append(text("p", "note", t("Run this command on this desktop once, approve Tailscale’s HTTPS setup if prompted, then show the QR code. Use a signed-in Tailscale device to scan it.")));
    const command = "tailscale serve --bg --https=47822 http://127.0.0.1:47821";
    setup.append(text("code", null, command));
    const copySetup = text("button", "copy-link", t("Copy setup command"));
    copySetup.type = "button";
    copySetup.addEventListener("click", async () => {
      await copyText(command);
      copySetup.textContent = t("Copied");
    });
    setup.append(copySetup);
    pair.append(setup);
    const shown = state.remotePairing;
    if (shown) {
      const img = document.createElement("img");
      img.className = "qr";
      img.alt = t("QR code for pairing");
      img.src = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(shown.svg)}`;
      pair.append(img);
      pair.append(text("div", "code", `${shown.code.slice(0, 4)} ${shown.code.slice(4)}`));
      pair.append(
        text(
          "div",
          "note",
          `${t("Valid once, until")} ${new Date(shown.expires_at).toLocaleTimeString()}`,
        ),
      );
      pair.append(text("div", "note url", shown.url));
      const copy = document.createElement("button");
      copy.type = "button";
      copy.className = "copy-link";
      copy.textContent = t("Copy link");
      copy.addEventListener("click", async () => {
        await copyText(shown.url);
        copy.textContent = t("Copied");
      });
      pair.append(copy);
      // Typed by hand where a camera is not an option (a simulator, a phone that cannot scan).
      const parts = (() => {
        try {
          const u = new URL(shown.url);
          return { host: u.searchParams.get("host"), port: u.searchParams.get("port") };
        } catch {
          return {};
        }
      })();
      const manual = text("div", "note manual", t("Or enter by hand in the app: "));
      manual.dataset.name = "mobile-manual";
      for (const [label, value] of [
        [t("Host"), shown.host ?? parts.host],
        [t("Port"), String(shown.port ?? parts.port ?? "")],
        [t("Code"), shown.code],
      ]) {
        if (!value) continue;
        const item = text("span", "manual-field");
        item.append(text("span", "label", `${label} `), text("code", null, value));
        manual.append(item, " ");
      }
      pair.append(manual);
    } else {
      pair.append(text("div", "note", t("Scan the QR from the Orochi app on your phone.")));
    }
    const make = document.createElement("button");
    make.type = "button";
    make.textContent = shown ? t("New code") : t("Show QR code");
    make.addEventListener("click", async () => {
      make.disabled = true;
      try {
        const made = await call("remote_pair", { secure: true });
        if (made) {
          state.remotePairing = { ...made, devices: devices.length };
          await drawScreen();
        } else {
          setup.open = true;
        }
      } finally {
        make.disabled = false;
      }
    });
    pair.append(make);
    host.append(pair);
  }

  const list = text("div", "card mobile-devices");
  list.dataset.name = "mobile-devices";
  list.append(text("div", "where", t("Paired phones")));
  const phones = devices.filter((device) => !device.computer);
  if (!phones.length) list.append(text("div", "note", t("None yet.")));
  for (const device of phones) {
    list.append(deviceRow(device));
  }
  host.append(list);
  if (standalone) host.append(options);
}

function deviceRow(device) {
  const row = text("div", "row device");
  row.dataset.device = device.id;
  row.append(text("span", "name", device.name));
  const seen = device.last_seen
    ? `${t("last seen")} ${new Date(device.last_seen).toLocaleString()}`
    : `${t("paired")} ${new Date(device.paired_at).toLocaleDateString()}`;
  row.append(text("span", "note", seen));
  const revoke = document.createElement("button");
  revoke.type = "button";
  revoke.textContent = t("Revoke");
  revoke.addEventListener("click", async () => {
    // Pressed twice, as a delete is: a stray click must not sign a phone out.
    if (revoke.dataset.sure !== "yes") {
      revoke.dataset.sure = "yes";
      revoke.textContent = t(device.computer ? "Revoke? This computer is signed out" : "Revoke? This phone is signed out");
      return;
    }
    await call("remote_revoke", { id: device.id });
    await drawScreen();
  });
  row.append(revoke);
  return row;
}

/// Settings, Other computers (docs/desktop-remote-design.md): the ones this one opens, the
/// person's others that Tailscale knows of, and who may open this one. A computer is asked with
/// a press and let in by a press there, beside the number both screens show.
async function drawPeers(host) {
  const known = (await call("peers", {})) || [];
  const card = text("div", "card peers");
  card.dataset.name = "peers";
  card.append(text("div", "where", t("Computers you can open here")));
  if (!known.length) card.append(text("div", "note", t("None yet.")));
  for (const peer of known) {
    const row = text("div", "row device");
    row.dataset.peer = peer.key;
    row.append(text("span", "name", peer.name), text("span", "note", peer.address));
    const open = text("button", null, t("Open"));
    open.type = "button";
    open.addEventListener("click", () => call("peer_open", { key: peer.key }));
    const remove = text("button", null, t("Remove"));
    remove.type = "button";
    remove.addEventListener("click", async () => {
      if (remove.dataset.sure !== "yes") {
        remove.dataset.sure = "yes";
        remove.textContent = t("Remove? It has to be connected again");
        return;
      }
      const told = await call("peer_remove", { key: peer.key });
      if (told === false) report(t("Removed here. That computer could not be reached, so it still lists this one until it is revoked there."));
      await drawComputers();
      await drawScreen();
    });
    row.append(open, remove);
    card.append(row);
  }
  const nearby = text("div", "nearby");
  nearby.setAttribute("aria-live", "polite");
  card.append(nearby);
  const again = text("button", null, t("Look again"));
  again.type = "button";
  again.addEventListener("click", () => lookNearby(nearby));
  card.append(again);
  host.append(card);

  const status = await call("remote_status", {});
  if (status) {
    const here = text("div", "card mobile-status mobile-devices");
    here.dataset.name = "this-computer";
    here.append(text("div", "where", t("This computer")));
    const on = document.createElement("input");
    on.type = "checkbox";
    on.checked = Boolean(status.enabled && status.findable);
    on.addEventListener("change", async () => {
      on.disabled = true;
      await call("remote_set_findable", { enabled: on.checked });
      await drawScreen();
    });
    const label = document.createElement("label");
    label.className = "row";
    label.append(on, text("span", null, t("Let my other computers find this one and ask to connect")));
    here.append(label);
    here.append(text("p", "note", t("Only computers signed in to Tailscale with your account can ask, and each one waits until you approve it here. An approved computer can read this one's conversations and give its agents work.")));
    if (on.checked && !status.running) here.append(text("div", "note error", status.error || t("Not running.")));
    const devices = ((await call("remote_devices", {})) || []).filter((device) => device.computer);
    if (devices.length) here.append(text("div", "where", t("Computers that can open this one")));
    for (const device of devices) here.append(deviceRow(device));
    host.append(here);
  }
  host.append(linkCard());
  await lookNearby(nearby);
}

/// The person's other computers that are on, each with what can be done about it.
async function lookNearby(box) {
  if (state.joining) return drawJoining(box);
  box.replaceChildren(text("div", "note", t("Looking for your other computers…")));
  let found;
  try {
    found = (await invoke("peers_nearby", {})) || [];
  } catch (error) {
    box.replaceChildren(text("div", "note error", peerSaid(error)));
    return;
  }
  if (state.joining) return drawJoining(box);
  box.replaceChildren(text("div", "where", t("Found on Tailscale")));
  if (!found.length) box.append(text("div", "note", t("No other computer of yours was found on Tailscale.")));
  const why = {
    closed: "Turn on “Let my other computers find this one” there",
    old: "Update Orochi there first",
    silent: "Orochi is not open there, or takes no connections",
  };
  for (const near of found) {
    const row = text("div", "row device");
    row.dataset.near = near.host;
    row.append(text("span", "name", near.name));
    if (near.state === "ready") {
      const ask = text("button", "primary", t("Connect"));
      ask.type = "button";
      ask.addEventListener("click", () => askToJoin(box, near, ask));
      row.append(ask);
    } else {
      row.append(text("span", "note", t(why[near.state] || why.silent)));
    }
    box.append(row);
  }
}

const spaced = (number) => `${number.slice(0, 3)} ${number.slice(3)}`;

function drawJoining(box) {
  const { near, number, giveUp } = state.joining;
  const row = text("div", "joining");
  row.append(text("div", null, t("Approve this computer on {name}, if it shows the same number.").replace("{name}", () => near.name)));
  row.append(text("div", "code", spaced(number)));
  const cancel = text("button", null, t("Cancel"));
  cancel.type = "button";
  cancel.addEventListener("click", giveUp);
  row.append(cancel);
  box.replaceChildren(row);
}

/// Asks, shows the number, and waits for the person there. It goes on while Settings is closed,
/// since the person may be walking over to the other computer.
async function askToJoin(box, near, button) {
  button.disabled = true;
  const again = async (said) => {
    if (state.settings !== "computers") {
      if (said) report(said);
      return;
    }
    const shown = document.querySelector?.("#settings-body .nearby") || box;
    await lookNearby(shown);
    if (said) shown.append(text("div", "note error", said));
  };
  let number;
  try {
    number = await invoke("peer_ask", { host: near.host });
  } catch (error) {
    return again(peerSaid(error));
  }
  const joining = { near, number, giveUp: async () => {
    state.joining = null;
    await call("peer_give_up", {});
    await again();
  } };
  state.joining = joining;
  drawJoining(box);
  let missed = 0;
  while (state.joining === joining) {
    await new Promise((done) => setTimeout(done, 1000));
    if (state.joining !== joining) return;
    try {
      const peer = await invoke("peer_answered", {});
      missed = 0;
      if (!peer) continue;
      if (state.joining === joining) state.joining = null;
      await drawComputers();
      if (state.settings === "computers") await drawScreen();
      return;
    } catch (error) {
      // One look that did not get through is not an answer.
      if (/cannot be reached|did not answer in time/.test(String(error)) && ++missed < 5) continue;
      if (state.joining !== joining) return;
      state.joining = null;
      return again(peerSaid(error));
    }
  }
}

/// For a computer Tailscale does not say is the person's: a link made on one, pasted on the other.
function linkCard() {
  const card = text("details", "card peer-link-card");
  card.append(text("summary", null, t("Connect with a link instead")));
  card.append(text("p", "note", t("For a computer signed in to Tailscale with another account. Make a link on the computer to open and paste it on the other one. It works once, for five minutes: whoever has it can connect.")));
  const said = text("div", "note error");
  said.hidden = true;
  const fail = (error) => {
    said.textContent = peerSaid(error);
    said.hidden = false;
  };
  const make = text("button", null, t("Make a link to this computer"));
  make.type = "button";
  const made = text("div", "note url");
  make.addEventListener("click", async () => {
    make.disabled = true;
    said.hidden = true;
    try {
      const status = await invoke("remote_status", {});
      if (!status?.running) await invoke("remote_enable", {});
      const { url } = await invoke("remote_pair", {});
      made.textContent = url;
      await copyText(url);
      make.textContent = t("Copied");
    } catch (error) {
      fail(error);
    }
    make.disabled = false;
  });
  const form = text("form", "row peer-add");
  const link = document.createElement("input");
  link.type = "text";
  link.className = "peer-link";
  link.placeholder = "orochi://pair?…";
  link.spellcheck = false;
  link.setAttribute("aria-label", t("Pairing link"));
  const add = text("button", null, t("Add computer"));
  add.type = "submit";
  form.append(link, add);
  form.addEventListener("submit", async (event) => {
    event.preventDefault?.();
    if (!link.value.trim() || add.disabled) return;
    add.disabled = true;
    said.hidden = true;
    try {
      await invoke("peer_add", { link: link.value });
    } catch (error) {
      add.disabled = false;
      fail(error);
      return;
    }
    await drawComputers();
    await drawScreen();
  });
  card.append(make, made, form, said);
  return card;
}

/// Another computer is asking to be let in: the person decides here, by the number it shows.
/// Closing the question any other way refuses it.
let askedBy = null;
async function watchAsking() {
  const dialog = el("joining");
  let ask = null;
  try {
    ask = await invoke("remote_asking", {});
  } catch {
    return;
  }
  if ((ask?.id || null) === askedBy) return;
  askedBy = ask?.id || null;
  if (!ask) {
    // It gave up, or nobody answered in time.
    if (dialog.open) dialog.close();
    return;
  }
  el("joining-title").textContent = t("{name} wants to connect").replace("{name}", () => ask.name);
  el("joining-number").textContent = spaced(ask.number);
  el("joining-body").textContent = t("Approve only if that computer shows this number. It will be able to read the conversations here and give the agents on this computer work.");
  el("joining-no").textContent = t("Decline the request");
  el("joining-yes").textContent = t("Approve");
  if (!dialog.open) dialog.showModal();
  el("joining-no").focus?.();
  if (!(typeof document.hasFocus === "function" ? document.hasFocus() : true)) {
    await call("notify", { title: el("joining-title").textContent, body: spaced(ask.number), sound: state.sound });
  }
}
async function decideAsking(allow) {
  const id = askedBy;
  if (el("joining").open) el("joining").close();
  if (!id) return;
  const taken = await call("remote_decide", { id, allow });
  if (allow && taken === false) report(t("That request is no longer waiting."));
  if (state.settings === "computers") await drawScreen();
}
if (!PEER) {
  el("joining-yes").addEventListener("click", () => decideAsking(true));
  el("joining-no").addEventListener("click", () => decideAsking(false));
  el("joining").addEventListener("cancel", () => decideAsking(false));
  setInterval(watchAsking, 1500);
}

/// Settings, Smartphone, without the app: the person's browser tabs in a phone's own browser
/// (docs/servo-browser-design.md §6). The listener lives in the broker; this page switches it,
/// pairs a phone and revokes one, and holds nothing but the code it was just given.
async function drawPhone(host) {
  state.phone = state.phone || { pairing: null };
  const config = await call("settings", {});
  if (!config) return;
  config.browser = config.browser || {};
  config.browser.remote = config.browser.remote || {};
  const remote = config.browser.remote;
  const row = (label, node) => {
    const card = text("div", "card");
    card.append(text("div", "where", label));
    card.append(node);
    return card;
  };
  const admin = (tool, args) => call("browser_admin", { tool, args: args || {} });
  const save = async (change, restart) => {
    change();
    if (!(await did("save_section", { section: "browser.remote", value: remote }))) return;
    if (restart) {
      state.phone.pairing = null;
      await admin("remote_stop");
      if (remote.enabled) await admin("remote_start");
    }
    await drawScreen();
  };

  const on = document.createElement("input");
  on.type = "checkbox";
  on.checked = Boolean(remote.enabled);
  on.addEventListener("change", () => save(() => { remote.enabled = on.checked; }, true));
  host.append(row(t("Show my browser tabs to a paired phone"), on));
  host.append(text("p", "caveat", t("Off until you turn it on. A phone is paired with a code shown here, and only the browser tabs are shown, never the conversation. Orochi never changes your network: reach it through Tailscale or an SSH tunnel to this computer.")));
  if (!remote.enabled) return;

  const bind = document.createElement("input");
  bind.type = "text";
  bind.spellcheck = false;
  bind.value = remote.bind || "127.0.0.1";
  bind.placeholder = "127.0.0.1";
  bind.addEventListener("change", () => save(() => { remote.bind = bind.value.trim() || "127.0.0.1"; }, true));
  host.append(row(t("Listen on (loopback, or a Tailscale address)"), bind));
  const lan = document.createElement("input");
  lan.type = "checkbox";
  lan.checked = Boolean(remote.insecure_lan);
  lan.addEventListener("change", () => save(() => { remote.insecure_lan = lan.checked; }, true));
  host.append(row(t("Allow a LAN address, unencrypted: anyone on that network can see what is typed"), lan));

  const status = (await admin("remote_status")) || {};
  const where = text("div", "path");
  where.append(text("span", null, status.running ? `${t("Listening on")} ${status.address}` : t("Not listening")));
  host.append(row(t("Status"), where));

  const pairing = state.phone.pairing;
  const pair = document.createElement("button");
  pair.type = "button";
  pair.textContent = t("Pair a phone");
  pair.addEventListener("click", async () => {
    const made = await admin("remote_pair");
    if (!made) return;
    state.phone.pairing = { url: made.url, code: made.code, until: Date.now() + (Number(made.expires_secs) || 300) * 1000 };
    await drawScreen();
  });
  const pairCard = row(t("Pair"), pair);
  if (pairing) {
    const url = text("code", "pair-url", pairing.url);
    const copy = document.createElement("button");
    copy.type = "button";
    copy.textContent = t("Copy");
    copy.addEventListener("click", () => copyText(pairing.url));
    const left = text("span", "note");
    left.dataset.pairUntil = String(pairing.until);
    left.textContent = `${t("Expires in")} ${Math.max(0, Math.round((pairing.until - Date.now()) / 1000))} s`;
    pairCard.append(url, copy, left);
    pairCard.append(text("div", "note", t("Open this address on the phone, through your Tailscale or tunnel address for this computer if it is not on loopback. It works once.")));
  }
  host.append(pairCard);

  const list = text("div", "devices");
  const devices = status.devices || [];
  if (!devices.length) list.append(text("p", "empty", t("No phone is paired.")));
  for (const device of devices) {
    const item = text("div", "card device");
    item.dataset.device = device.id;
    const connected = device.connected || (status.connected || []).includes(device.id);
    item.append(text("div", "where", `${device.name}${connected ? ` · ${t("connected")}` : ""}`));
    item.append(text("div", "note", `${t("last used")} ${span(Date.now() - Number(device.last_seen) * 1000)}`));
    const revoke = document.createElement("button");
    revoke.type = "button";
    revoke.textContent = t("Revoke");
    revoke.addEventListener("click", async () => {
      await admin("remote_revoke", { id: device.id });
      await drawScreen();
    });
    item.append(revoke);
    list.append(item);
  }
  host.append(row(t("Paired phones"), list));
}

// A pairing code is shown for as long as it works, counted down in place.
setInterval(() => {
  const phone = state.phone;
  if (!phone?.pairing) return;
  const left = Math.round((phone.pairing.until - Date.now()) / 1000);
  for (const node of document.querySelectorAll?.("[data-pair-until]") || []) {
    node.textContent = `${t("Expires in")} ${Math.max(0, left)} s`;
  }
  if (left <= 0) {
    phone.pairing = null;
    if (state.settings === "mobile") drawScreen();
  }
}, 1000);

// Role definitions belong to the user, not to a particular conversation. Read the settings
// again at save time so editing a role does not overwrite other settings changed meanwhile.
async function drawAgentRoles(host) {
  const [catalog, config] = await Promise.all([call("org_roles", {}), call("settings", {})]);
  if (!catalog || !config) {
    host.append(text("p", "empty", t("The roles could not be read.")));
    return;
  }
  const overrides = new Set((config.org?.roles || []).map((role) => role.name));
  const builtins = new Set(catalog.builtins || []);
  host.append(text("p", "caveat", t("Changes apply to new work in the next conversation turn. Running agents keep their current role.")));
  host.append(text("p", "caveat", t("Team leads can hire members only when organization teams are enabled and the team depth is at least 2.")));

  const team = text("div", "card");
  const enabled = document.createElement("input");
  enabled.type = "checkbox";
  enabled.checked = Boolean(config.org?.enabled);
  const enabledLabel = document.createElement("label");
  enabledLabel.append(text("div", "where", t("Enable organization teams")), enabled);
  const depth = document.createElement("input");
  depth.type = "number";
  depth.min = "1";
  depth.value = String(config.org?.max_depth ?? 1);
  const depthLabel = document.createElement("label");
  depthLabel.append(text("div", "where", t("Maximum team depth")), depth);
  const limitInput = (key, caption, fallback) => {
    const input = document.createElement("input");
    input.type = "number";
    input.min = "1";
    input.max = "64";
    input.dataset.field = key;
    input.value = String(config.org?.[key] ?? fallback);
    const label = document.createElement("label");
    label.append(text("div", "where", t(caption)), input);
    return { label, input };
  };
  const members = limitInput("max_members", "Concurrent sessions including the lead", 64);
  const reports = limitInput("max_reports", "Direct reports per lead", 64);
  const saveTeam = document.createElement("button");
  saveTeam.type = "button";
  saveTeam.textContent = t("Save team settings");
  saveTeam.addEventListener("click", async () => {
    if (!/^\d+$/.test(depth.value) || Number(depth.value) < 1) {
      report(t("Enter a positive team depth."));
      return;
    }
    if ([members.input, reports.input].some((input) =>
      !/^\d+$/.test(input.value) || Number(input.value) < 1 || Number(input.value) > 64)) {
      report(t("Choose a limit from 1 to 64."));
      return;
    }
    try {
      await invoke("save_org_team", { enabled: enabled.checked, maxDepth: Number(depth.value),
        maxMembers: Number(members.input.value), maxReports: Number(reports.input.value) });
      report(t("Team settings saved."));
    } catch (error) { report(String(error)); }
  });
  const limits = text("div", "team-limits");
  limits.append(members.label, reports.label, depthLabel);
  team.append(text("p", "caveat", t("Orochi sizes each team to the work and available quota. Independent writers use separate Git worktrees.")), limits, enabledLabel, saveTeam);
  host.append(team);

  const refreshRoles = async () => {
    host.replaceChildren();
    if (state.settings === "roles") await drawAgentRoles(host);
  };
  const reload = document.createElement("button");
  reload.type = "button";
  reload.textContent = t("Reload roles");
  reload.addEventListener("click", refreshRoles);
  host.append(reload);
  const write = async (command, args) => {
    try {
      await invoke(command, args);
      await refreshRoles();
      report(t("Role saved."));
    } catch (error) {
      report(String(error));
    }
  };
  const editor = (role, isNew = false) => {
    const card = text("div", "card");
    card.dataset.role = role.name || "new";
    const field = (caption, input) => {
      const label = document.createElement("label");
      label.append(text("div", "where", t(caption)), input);
      card.append(label);
    };
    const name = document.createElement("input");
    name.type = "text";
    name.value = role.name || "";
    name.disabled = !isNew;
    name.placeholder = "security-reviewer";
    name.dataset.field = "name";
    field("Role name", name);
    const instruction = document.createElement("textarea");
    instruction.rows = 3;
    instruction.value = role.instruction || "";
    instruction.dataset.field = "instruction";
    field("What this role does", instruction);
    const writes = document.createElement("input");
    writes.type = "checkbox";
    writes.checked = Boolean(role.writes);
    writes.dataset.field = "writes";
    field("May change files", writes);
    const lead = document.createElement("input");
    lead.type = "checkbox";
    lead.checked = Boolean(role.lead);
    lead.dataset.field = "lead";
    field("May lead a team", lead);
    const hires = document.createElement("input");
    hires.type = "text";
    hires.value = (role.may_hire || []).join(", ");
    hires.dataset.field = "may_hire";
    field("Roles this lead may hire (comma-separated; blank means any)", hires);
    const max = document.createElement("input");
    max.type = "number";
    max.min = "1";
    max.value = role.max_reports == null ? "" : String(role.max_reports);
    max.dataset.field = "max_reports";
    field("Maximum direct reports (blank uses the organization limit)", max);
    const save = document.createElement("button");
    save.type = "button";
    save.textContent = t(isNew ? "Add role" : "Save role");
    save.addEventListener("click", () => {
      const id = name.value.trim();
      const limit = max.value.trim();
      if (!/^[a-z0-9-]{1,24}$/.test(id) || !instruction.value.trim()
          || (limit && (!/^\d+$/.test(limit) || Number(limit) < 1))) {
        report(t("Enter a role name using lowercase letters, numbers or hyphens, an instruction, and a positive report limit."));
        return;
      }
      if (isNew && catalog.roles.some((r) => r.name === id)) {
        report(t("That role already exists."));
        return;
      }
      const entry = { name: id, instruction: instruction.value.trim(), writes: writes.checked,
        lead: lead.checked, may_hire: hires.value.split(",").map((s) => s.trim()).filter(Boolean),
        max_reports: limit ? Number(limit) : null };
      write("save_org_role", { operation: isNew ? "create" : "update", role: entry,
        expected: isNew ? null : role });
    });
    card.append(save);
    if (!isNew && overrides.has(role.name)) {
      const remove = document.createElement("button");
      remove.type = "button";
      remove.textContent = t(builtins.has(role.name) ? "Restore default" : "Delete role");
      remove.addEventListener("click", () => write("remove_org_role", { expected: role }));
      card.append(remove);
    }
    return card;
  };
  const add = document.createElement("button");
  add.type = "button";
  add.textContent = t("New role");
  const newRole = document.createElement("div");
  add.addEventListener("click", () => {
    add.remove();
    newRole.append(editor({}, true));
  });
  host.append(add, newRole);
  for (const role of catalog.roles) host.append(editor(role));
}

async function drawSettingsPage(page, host) {
  const field = (label, node) => {
    const row = text("div", "card");
    row.append(text("div", "where", label));
    row.append(node);
    return row;
  };
  if (page === "roster") {
    const roster = await call("roster", {});
    drawRoster(host, roster);
    drawHarnesses(host, (await call("harnesses", {})) || [], roster?.agents || []);
    return;
  }
  if (page === "profiles") {
    await drawProfiles(host);
    return;
  }
  if (page === "roles") {
    await drawAgentRoles(host);
    return;
  }
  if (page === "preferences") {
    const remembered = await call("memory", {});
    const notes = document.createElement("textarea");
    notes.rows = 10;
    notes.value = remembered?.user || "";
    notes.placeholder =
      t("One line each, in your own words. For example:\nSmall edits go to the local model.\nDesign questions go to Claude.\nKeep diffs small.");
    notes.addEventListener("change", () => call("save_memory", { text: notes.value }));
    host.append(field(t("Your preferences"), notes));
    host.append(
      text(
        "p",
        "caveat",
        t("Read when a task is routed: a preference tilts the choice toward or away from an agent or model, and never overrides the list under Agents and models. Agents never write this, and it is never sent to a routing adviser."),
      ),
    );
    return;
  }
  if (page === "accounts") {
    const agents = (await call("agents", {})) || [];
    if (!agents.length) {
      host.append(text("p", "empty", t("Nothing has been run yet.")));
      return;
    }
    host.append(
      screenRows(
        [["Agent"], ["Model"], ["State"], ["Cooling", true], ["Quota"]],
        agents.map((a) => [
          [a.agent],
          [a.model === "*" ? t("whole account") : a.model],
          [a.status],
          [a.cooling ? `${a.cooling}s` : "—", true],
          [a.windows.some((w) => w[3]) ? gauge(Math.min(...a.windows.filter((w) => w[3]).map((w) => w[1]))) : "—"],
        ]),
      ),
    );
    return;
  }
  if (page === "sandboxes") {
    await drawSandboxes(host);
    return;
  }
  if (page === "general") {
    drawGeneral(host);
    return;
  }
  if (page === "conversations") {
    const config = await call("settings", {});
    if (!config) return;
    // The conversation store is the one place Orochi keeps your own text, so it is the one
    // place with a switch, a window and a way to remove what is there.
    const activity = config.activity || {};
    const keep = document.createElement("input");
    keep.type = "number";
    keep.value = String(activity.retention_days ?? 30);
    keep.addEventListener("change", async () => {
      activity.retention_days = Number(keep.value);
      await did("save_section", { section: "activity", value: activity });
      await drawScreen();
    });
    host.append(field(t("Keep conversations for (days; 0 keeps them until deleted)"), keep));

    const on = document.createElement("input");
    on.type = "checkbox";
    on.checked = activity.enabled !== false;
    on.addEventListener("change", async () => {
      activity.enabled = on.checked;
      await did("save_section", { section: "activity", value: activity });
      await drawScreen();
    });
    host.append(field(t("Record conversations at all"), on));

    const wipe = document.createElement("button");
    wipe.textContent = t("Delete every conversation");
    wipe.addEventListener("click", async () => {
      if (wipe.dataset.sure !== "yes") {
        wipe.dataset.sure = "yes";
        wipe.textContent = t("This cannot be undone — click again");
        return;
      }
      const removed = await call("forget_all", {});
      report(`Deleted ${removed} conversation${removed === 1 ? "" : "s"}.`);
      state.thread = null;
      await refresh(true);
    });
    host.append(field("History", wipe));
    return;
  }
  if (page === "storage") {
    await drawStorage(host);
    return;
  }
  if (page === "resources") {
    await drawResources(host);
    return;
  }
  if (page === "mcp") {
    await drawMcp(host);
    return;
  }
  if (page === "skills" || page === "plugins") {
    await drawExtensions(host, page);
    return;
  }
  if (page === "mobile") {
    const standalone = state.mobilePage;
    const mobile = text("div", "mobile-content");
    host.append(mobile);
    if (!standalone) mobile.append(text("h3", null, t("Orochi mobile app")));
    await drawMobile(mobile);
    if (standalone) return;
    // The other way in: no app, the phone's own browser, and only the browser tabs.
    const web = text("details", "phone-web");
    web.append(text("summary", null, t("Without the app: see browser tabs in the phone's browser")));
    await drawPhone(web);
    mobile.append(web);
    return;
  } else if (page === "computers") {
    await drawPeers(host);
    return;
  }
  if (page === "decision") {
    // The same choice the setup dialog offers, on a page of its own.
    const view = await call("setup_status", {});
    state.decisionView = view;
    state.decisionAt = Date.now();
    if (!view?.decision) return;
    const redraw = async (fresh) => {
      if (state.settings !== "decision") return;
      if (fresh) return drawScreen();
      // A choice clicked: drawn again from what was read, without asking the core.
      host.replaceChildren(decisionSection(state.decisionView, redraw, false));
    };
    host.append(decisionSection(view, redraw, false));
    return;
  }
  if (page === "notifications") {
    // A sound is this window's, not Orochi's: kept where the window keeps its own things.
    const sound = document.createElement("input");
    sound.type = "checkbox";
    sound.checked = state.sound;
    sound.addEventListener("change", () => {
      state.sound = sound.checked;
      remember("sound", state.sound);
    });
    host.append(field(t("Play a sound with notifications"), sound));
    const history = await call("work_notices", {});
    if (history?.length) {
      host.append(text("h3", null, t("Recent notifications")));
      for (const notice of history) {
        const label = { action: "Action required", completed: "Work completed", brain: "Message from Orochi Brain" }[notice.kind];
        const button = text("button", "", `${t(label)} · ${notice.title}`);
        button.addEventListener("click", () => void goToWorkNotice(notice.id));
        host.append(field(new Date(notice.created_at).toLocaleString(), button));
      }
    }
    await routinesApi()?.drawNotifySettings(host, routinesContext());
    return;
  }
  if (page === "routines") {
    await routinesApi()?.drawRoutineSettings(host, routinesContext());
    return;
  }
  if (page === "insights") {
    const stats = (await call("insights", {})) || [];
    host.append(text("h3", null, t("What the routes have done")));
    if (!stats.length) {
      host.append(text("p", "empty", t("No verified runs yet.")));
      return;
    }
    host.append(
      screenRows(
        [["Agent"], ["Model"], ["Task"], ["Verified", true], ["Failed", true], ["Success", true], ["Tokens", true], ["Weak", true]],
        stats.map((s) => [
          [s.agent],
          [s.model],
          [s.task_type],
          [String(s.verified), true],
          [String(s.failures), true],
          [s.verified ? `${Math.round(s.success_rate * 100)}%` : "—", true],
          [s.verified ? Math.round(s.mean_tokens).toLocaleString() : "—", true],
          [String(s.weak), true],
        ]),
      ),
    );
    host.append(
      text(
        "p",
        "caveat",
        t("Verified counts are measured; weak signals are what you did next, which Orochi weighs far less. These are its own estimates."),
      ),
    );
  }
}

// Everything that is not a conversation is a page of Settings, Setup among them, so the foot of
// the sidebar is one button that opens it.
el("settings-btn").addEventListener("click", () => openPanel("settings"));

// A project library, independent of the thread and its checkout.
let artifactView = null;
const artifactThread = () => state.workspace ? workspaceId(state.workspace) : state.thread;
function syncArtifacts() {
  if (!el("pane-artifact").hidden && artifactThread() !== artifactView?.thread) openArtifacts();
}

function artifactPreview(doc) {
  if (doc.format === "markdown") return markdown(doc.body);
  if (doc.format === "text") return text("pre", "artifact-source", doc.body);
  // Parse in an inert template. Even a sandboxed iframe can navigate itself
  // through a refresh directive, so only static document elements survive.
  const template = document.createElement("template");
  template.innerHTML = doc.body;
  const allowed = new Set("div section article header footer main aside nav h1 h2 h3 h4 h5 h6 p span pre code blockquote ol ul li b strong i em u s br hr table thead tbody tfoot tr td th caption style details summary small mark sub sup dl dt dd figure figcaption".split(" "));
  for (const node of template.content.querySelectorAll("*")) {
    if (!allowed.has(node.localName)) { node.remove(); continue; }
    for (const attr of [...node.attributes]) {
      if (!["class","id","style","colspan","rowspan","open"].includes(attr.name)) node.removeAttribute(attr.name);
    }
  }
  const frame = document.createElement("iframe");
  frame.setAttribute("sandbox", "");
  frame.title = doc.title;
  frame.srcdoc = `<!doctype html><meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'"><style>body{font:15px/1.6 system-ui;padding:12px;overflow-wrap:anywhere}pre{white-space:pre-wrap}</style>` + template.innerHTML;
  return frame;
}

function openArtifacts() {
  const host = el("pane-artifact");
  const thread = artifactThread();
  const view = artifactView = { thread };
  const active = () => view === artifactView && thread === artifactThread();
  const request = (action, fields = {}) => invoke("artifact", { thread, request: { action, ...fields } });
  const error = text("p", "artifact-error");
  error.setAttribute("role","alert");
  const button = (label, run, klass) => {
    const b = text("button", klass, t(label));
    b.type = "button";
    b.addEventListener("click", async () => {
      if (!active() || b.disabled) return;
      error.textContent = "";
      b.disabled = true;
      try { await run(); }
      catch (e) { error.textContent = e.message || String(e); }
      finally { b.disabled = false; }
    });
    return b;
  };
  const area = text("div", "artifact-body");
  const toolbar = text("div", "artifact-bar");
  host.replaceChildren(toolbar, error, area);
  if (!thread) { area.append(text("p","empty",t("Open a local project to use Artifact."))); return; }
  const render = (...nodes) => {
    toolbar.replaceChildren(...nodes);
    area.replaceChildren();
    host.scrollTop = 0;
  };
  const formats = { markdown: "Markdown", html: "HTML", text: t("Plain text") };
  const back = () => button("Back", list);
  const summary = doc => text("small", null, [formats[doc.format], doc.project, doc.author === "You" ? t("You") : doc.author, new Date(doc.updated).toLocaleString()].join(" · "));
  async function list() {
    const rows = await request("list");
    if (!active()) return;
    render(button("New document", () => edit(), "primary"), button("Import file", () => file.click()), button("Refresh", list));
    const file = document.createElement("input");
    file.type = "file";
    file.accept = ".md,.markdown,.html,.htm,.txt";
    file.hidden = true;
    file.addEventListener("change", async () => {
      const f = file.files[0];
      if (!f) return;
      if (f.size > 1048576) { error.textContent = t("Maximum file size is 1 MiB."); return; }
      try {
        const body = await f.text();
        if (active()) edit({ title: f.name, format: /\.html?$/i.test(f.name) ? "html" : /\.md$|\.markdown$/i.test(f.name) ? "markdown" : "text", body });
      } catch (e) { error.textContent = String(e); }
    });
    const search = text("input", "artifact-search");
    search.type = "search";
    search.placeholder = t("Search title, project or author");
    const results = text("div", "artifact-list");
    const draw = () => {
      results.replaceChildren();
      for (const doc of rows) {
        if (!lowered([doc.title,doc.project,doc.author,doc.format].join(" ")).includes(lowered(search.value || ""))) continue;
        const row = button("", () => read(doc.id), "artifact-row");
        row.append(text("strong", null, doc.title), summary(doc));
        if (!doc.owned) row.append(text("small", null, t("Shared with this project")));
        results.append(row);
      }
      if (!results.children.length) results.append(text("p","empty", t(rows.length ? "No matches" : "Keep project knowledge here, outside Git.")));
    };
    search.addEventListener("input", draw);
    area.append(file, search, results);
    draw();
  }
  async function read(id) {
    const doc = await request("read", { id });
    if (!active()) return;
    const key = { id, revision: doc.revision };
    render(back(), button("Copy", () => copyText(doc.body)), button("Refresh", () => read(id)));
    if (doc.owned) toolbar.append(button("Edit", () => edit(doc)), button("Delete", async () => {
      if (await ask({ title: t("Delete document?"), body: doc.title, verb: t("Delete") }) && active()) {
        await request("delete",key);
        await list();
      }
    }));
    area.append(text("h3", null, doc.title), summary(doc));
    if (doc.owned) {
      const share = text("details","artifact-share");
      share.append(text("summary",null,t("Share with projects") + " · " + doc.targets.filter(x => x.enabled).length));
      share.append(text("p",null,t("Shared projects can read this document and future edits.")));
      for (const target of doc.targets) {
        const label = target.enabled ? "Revoke sharing" : "Share";
        const row = text("div", "artifact-bar");
        row.append(text("span",null,target.name),button(label,async () => {
          if (!await ask({title:t(label),body:doc.title + " → " + target.name,verb:t(label)}) || !active()) return;
          await request("share",{...key,project:target.id,enabled:!target.enabled});
          await read(id);
        }));
        share.append(row);
      }
      area.append(share);
    } else area.append(text("p","empty",t("Shared with this project")));
    area.append(artifactPreview(doc));
  }
  function edit(doc = {}) {
    const title = text("input", "artifact-title");
    title.placeholder = t("Document title");
    title.maxLength = 180;
    title.value = doc.title || "";
    const format = text("select","artifact-format");
    for (const [key, label] of Object.entries(formats)) {
      const opt = text("option",null,label);
      opt.value = key;
      format.append(opt);
    }
    format.value = doc.format || "markdown";
    const body = text("textarea","artifact-content");
    body.placeholder = t("Write or paste content");
    body.value = doc.body || "";
    const payload = () => ({ title:title.value.trim(), format:format.value, body:body.value });
    const preview = text("div", "artifact-preview");
    const toggle = button("Preview", () => {
      body.hidden = !body.hidden;
      toggle.textContent = t(body.hidden ? "Edit" : "Preview");
      preview.replaceChildren(...(body.hidden ? [artifactPreview(payload())] : []));
    });
    render(button("Save", async () => {
      const result = await request(doc.id ? "update" : "create", doc.id ? {id:doc.id,revision:doc.revision,...payload()} : payload());
      if (active()) await read(result.id);
    },"primary"),toggle,button("Cancel", () => doc.id ? read(doc.id) : list()));
    area.append(title, format, body, preview, text("small",null,t("Visible to this project. Saved outside Git.")));
    title.focus?.();
  }
  list().catch(e => { error.textContent = e.message || String(e); });
}

function showPane(pane, { draw = true } = {}) {
  for (const other of document.querySelectorAll(".tab")) {
    const on = other.dataset.pane === pane;
    other.setAttribute("aria-selected", String(on));
    el(`pane-${other.dataset.pane}`).hidden = !on;
  }
  // The tree is read when it is looked at, not while it is out of sight.
  if (pane === "files" && draw) drawFiles(true);
  if (pane === "git" && draw) drawGit();
  if (pane === "artifact") syncArtifacts();
  if (pane === "board" && board.stale) paintBoard();
}
for (const tab of document.querySelectorAll(".tab")) {
  tab.addEventListener("click", () => showPane(tab.dataset.pane));
}

// Files ---------------------------------------------------------------------
// The thread's working tree, read from the disk (docs/files-pane-design.md). Nothing here is a
// row: the tree is the user's own, and what the pane reads it keeps only on screen.
const TREE_MARKS = {
  modified: "M", added: "A", deleted: "D", renamed: "R", untracked: "U", conflict: "!",
};

function freshTree(thread) {
  return {
    thread,
    open: new Set(thread ? remembered(`tree:${thread}`) : []),
    dirs: new Map(),
    // The file the viewer shows, the line it was opened at, and a newer read of it that is
    // offered rather than swapped in under the reader.
    file: null,
    line: null,
    stale: null,
    stat: null,
    source: false,
    by: "name",
    query: "",
    hits: undefined,
    asked: 0,
    timer: null,
    repository: true,
    partial: false,
    cursor: null,
    visible: [],
    wide: false,
    status: null,
  };
}
state.tree = freshTree(null);

const filesShown = () => !el("pane-files").hidden;
const quietly = async (name, args) => {
  try {
    return await invoke(name, args);
  } catch {
    return null;
  }
};

/// Where a path an agent named sits in this thread's tree, or null when it is not in it.
function inTree(path) {
  if (typeof path !== "string" || !path) return null;
  if (!path.startsWith("/")) return path.replace(/^\.\//, "");
  const cwd = state.cwd;
  if (cwd && path.startsWith(`${cwd}/`)) return path.slice(cwd.length + 1);
  return null;
}

function size(bytes) {
  if (bytes < 1024) return `${bytes} B`;
  const kib = bytes / 1024;
  return kib < 1024 ? `${kib.toFixed(kib < 10 ? 1 : 0)} KiB` : `${(kib / 1024).toFixed(1)} MiB`;
}

function action(label, run, klass = "act") {
  const node = text("button", klass, label);
  node.type = "button";
  node.addEventListener("click", (event) => {
    event.stopPropagation();
    run();
  });
  return node;
}

function badge(status) {
  if (status === "ignored") return drawn("ban", "badge");
  return text("span", "badge", TREE_MARKS[status] || "");
}

async function loadDir(dir) {
  const entries = await quietly("tree_list", { thread: state.tree.thread, dir });
  if (entries) state.tree.dirs.set(dir, entries);
  return entries !== null;
}

/// Reads the tree again — when the pane is shown, when asked, when a turn ends — keeping what
/// was open open, and the file that was being read.
async function drawFiles(reread) {
  const tree = state.tree;
  el("files-where").textContent = state.where || "";
  if (!tree.thread) return;
  if (reread || !tree.dirs.has("")) {
    const read = await call("tree_refresh", { thread: tree.thread });
    if (state.tree !== tree) return;
    tree.repository = read?.repository ?? Boolean(PEER);
    tree.partial = read?.partial ?? false;
    tree.dirs.clear();
    await loadDir("");
    // Parents before children, and a folder that has gone is forgotten.
    for (const dir of [...tree.open].sort()) {
      const parent = dir.includes("/") ? dir.slice(0, dir.lastIndexOf("/")) : "";
      if (!tree.dirs.has(parent) || !(await loadDir(dir))) tree.open.delete(dir);
    }
    if (tree.file) {
      const fresh = await quietly("tree_read", { thread: tree.thread, path: tree.file.path });
      if (fresh && fresh.modified_at !== tree.file.modified_at) tree.stale = fresh;
    }
  }
  el("files-where").textContent =
    (state.where || "") + (tree.partial ? ` · ${t("partial")}` : "");
  drawBy();
  if (tree.file) drawViewer();
  else drawTreeRows();
}

function drawBy() {
  for (const button of document.querySelectorAll(".by")) {
    button.setAttribute("aria-selected", String(button.dataset.by === state.tree.by));
    if (button.dataset.by === "content") {
      button.disabled = !state.tree.repository;
      button.title = state.tree.repository ? "" : t("Content search needs a git repository.");
    }
  }
}

function drawTreeRows() {
  const tree = state.tree;
  const host = el("tree");
  el("viewer").hidden = true;
  host.hidden = false;
  host.replaceChildren();
  if (tree.query.trim().length >= 2 && tree.hits !== undefined) {
    drawHits(host);
    return;
  }
  tree.visible = [];
  const walk = (dir, depth) => {
    for (const entry of tree.dirs.get(dir) || []) {
      tree.visible.push(entry);
      host.append(entryRow(entry, depth));
      if (entry.kind === "dir" && tree.open.has(entry.path)) walk(entry.path, depth + 1);
    }
  };
  walk("", 0);
  if (!tree.visible.length) host.append(text("p", "empty", t("Nothing in this folder.")));
}

function entryRow(entry, depth) {
  const row = text("div", "entry");
  row.dataset.path = entry.path;
  row.dataset.kind = entry.kind;
  // A folder shows what is under it; an ignored one is ignored whatever is inside.
  const status = entry.kind === "dir" && entry.status !== "ignored" ? entry.within : entry.status;
  if (status) row.dataset.status = status;
  if (entry.missing) row.dataset.missing = "true";
  row.setAttribute("role", "treeitem");
  row.style.paddingLeft = `${6 + depth * 14}px`;
  if (state.tree.cursor === entry.path) row.setAttribute("aria-selected", "true");
  if (entry.kind === "dir") {
    const open = state.tree.open.has(entry.path);
    row.setAttribute("aria-expanded", String(open));
    row.append(drawn(open ? "chevron-down" : "chevron-right", "fold"));
  } else {
    row.append(text("span", "fold"));
  }
  row.append(drawn(entry.kind === "dir" ? "folder" : entry.kind === "symlink" ? "link" : "file"));
  row.append(text("span", "name", entry.name));
  row.append(badge(status));
  row.addEventListener("click", () => choose(entry));
  menuOn(row, () => fileMenu(state.tree.thread, entry.path, { dir: entry.kind === "dir", missing: entry.missing, open: () => choose(entry), tree: true }));
  return row;
}

async function choose(entry) {
  state.tree.cursor = entry.path;
  if (entry.kind === "dir") return toggleDir(entry.path);
  if (entry.missing) {
    report(`${entry.path}: ${t("deleted")}`);
    return drawTreeRows();
  }
  return openFile(entry.path);
}

async function toggleDir(path, opening = !state.tree.open.has(path)) {
  const tree = state.tree;
  if (opening) {
    if (!tree.dirs.has(path) && !(await loadDir(path))) return;
    tree.open.add(path);
  } else {
    tree.open.delete(path);
  }
  remember(`tree:${tree.thread}`, [...tree.open]);
  drawTreeRows();
}

async function openFile(path, line = null) {
  const tree = state.tree;
  const file = await call("tree_read", { thread: tree.thread, path });
  if (!file || state.tree !== tree) return;
  // The folders it is in are opened, so going back shows where it is.
  const parts = path.split("/");
  for (let i = 1; i < parts.length; i += 1) {
    const dir = parts.slice(0, i).join("/");
    if (tree.dirs.has(dir) || (await loadDir(dir))) tree.open.add(dir);
  }
  remember(`tree:${tree.thread}`, [...tree.open]);
  Object.assign(tree, { file, line, stale: null, source: false, cursor: path, stat: null });
  // What the tree has against HEAD for this file, which opens its diff in Changes.
  if (["modified", "added", "renamed", "conflict"].includes(file.status)) {
    const rows = (await call("tree_files", { thread: tree.thread, scope: "unstaged" })) || [];
    tree.stat = rows.find((row) => row.path === path) || null;
  }
  drawViewer();
}

/// Opens the Files pane at a path, from anywhere else in the window.
async function showFiles(path, line = null) {
  showPane("files", { draw: false });
  await drawFiles(!state.tree.dirs.has(""));
  if (path) await openFile(path, line);
}

function closeFile() {
  state.tree.file = null;
  state.tree.stale = null;
  state.tree.wide = false;
  widen();
  drawTreeRows();
}

function mention(path) {
  const box = el("message");
  const gap = box.value && !/\s$/.test(box.value) ? " " : "";
  box.value = `${box.value}${gap}@${path} `;
  box.focus?.();
}

const isMarkdown = (path) => /\.(md|markdown|mdx)$/i.test(path);

function drawViewer() {
  const tree = state.tree;
  const file = tree.file;
  el("tree").hidden = true;
  const host = el("viewer");
  host.hidden = false;
  host.replaceChildren();

  const head = text("div", "viewer-head");
  const back = action("", closeFile, "back");
  back.append(drawn("arrow-left"));
  back.setAttribute("aria-label", t("Back to the folder"));
  head.append(back);
  const crumbs = text("span", "crumbs");
  const parts = file.path.split("/");
  parts.forEach((part, index) => {
    if (index) crumbs.append(text("span", "sep", "/"));
    if (index === parts.length - 1) {
      crumbs.append(text("span", "here", part));
      return;
    }
    const dir = parts.slice(0, index + 1).join("/");
    crumbs.append(
      action(part, () => {
        state.tree.cursor = dir;
        closeFile();
      }, "crumb"),
    );
  });
  head.append(crumbs);
  head.append(badge(file.status));
  const wide = action("", () => {
    tree.wide = !tree.wide;
    widen();
  }, "widen");
  wide.append(drawn("maximize"));
  wide.setAttribute("aria-label", t("Widen"));
  head.append(wide);
  host.append(head);

  const meta = text("div", "viewer-meta");
  meta.append(
    text("span", null, file.binary || file.image ? size(file.bytes) : `${file.lines} ${t("lines")} · ${size(file.bytes)}`),
  );
  if (tree.stat) {
    const stat = action("", () => openChangesAt(file.path), "stat");
    stat.append(text("span", "add", `+${tree.stat.added}`));
    stat.append(document.createTextNode(" "));
    stat.append(text("span", "del", `−${tree.stat.removed}`));
    meta.append(stat);
  }
  host.append(meta);

  const thread = tree.thread;
  const actions = text("div", "viewer-actions");
  if (!PEER) {
    actions.append(action(t("Open in editor"), () => call("open_path", { thread, path: file.path, reveal: false })));
    actions.append(action(t("Reveal"), () => call("open_path", { thread, path: file.path, reveal: true })));
  }
  actions.append(action(t("Open in tab"), () => openFileTab(file.path, { line: tree.line })));
  if (!PEER && /\.html?$/i.test(file.path)) actions.append(action(t("Preview"), () => openBrowserTab("", file.path)));
  actions.append(action(t("Add to message"), () => mention(file.path)));
  actions.append(action(t("Copy path"), () => window.navigator?.clipboard?.writeText?.(file.path)));
  if (viewKind(file)) {
    actions.append(action(viewToggleLabel(file, tree.source), () => {
      tree.source = !tree.source;
      drawViewer();
    }));
  }
  host.append(actions);

  if (tree.stale) {
    const bar = text("div", "viewer-bar");
    bar.append(text("span", null, t("changed on disk")));
    bar.append(action(t("Reload"), () => {
      tree.file = tree.stale;
      tree.stale = null;
      drawViewer();
    }));
    host.append(bar);
  }
  if (state.comments.length) {
    const bar = text("div", "viewer-bar");
    bar.append(text("span", null, `${state.comments.length} ${t("comments waiting")}`));
    bar.append(action(t("Send"), () => el("review-form").requestSubmit()));
    host.append(bar);
  }

  fileBody(host, file, { thread, line: tree.line, source: tree.source, redraw: drawViewer });
}

/// What a file shows: the picture, a note for a binary, the rendered page or the numbered text.
/// The Files pane's viewer and a file tab draw the same thing.
function fileBody(host, file, o) {
  if (file.image) {
    const image = document.createElement("img");
    image.className = "image";
    image.src = file.image;
    image.alt = file.path;
    host.append(image);
    return;
  }
  if (!o.source && /\.(glb|gltf|obj|stl|ply)$/i.test(file.path)) {
    frameView(host, file, o, "model");
    return;
  }
  if (file.binary && /\.(pdf|docx|xlsx|pptx)$/i.test(file.path)) {
    frameView(host, file, o, file.path.split(".").pop().toLowerCase());
    return;
  }
  const plays = file.binary ? mediaKind(file.path) : null;
  if (plays) {
    const stage = text("div", "media-stage");
    stage.dataset.fit = "true";
    const node = treeMedia(o.thread, file.path, plays, file.modified_at);
    node.addEventListener("error", () => {
      const line = text("p", "empty", `${t("This cannot be shown here")} · ${size(file.bytes)}`);
      if (!PEER) line.append(" · ", action(t("Open in its app"), () => call("open_path", { thread: o.thread, path: file.path, reveal: false })));
      stage.replaceChildren(line);
    });
    stage.append(node);
    host.append(stage);
    return;
  }
  if (file.binary) {
    const line = text("p", "empty");
    line.append(document.createTextNode(`${t("binary or not UTF-8")} · ${size(file.bytes)}`));
    if (!PEER) line.append(" · ", action(t("Open in editor"), () => call("open_path", { thread: o.thread, path: file.path, reveal: false })));
    host.append(line);
    return;
  }
  if (!o.source && documentView(host, file)) {
    // Drawn as what it is.
  } else {
    const code = text("div", "code");
    const lines = file.text.split("\n");
    if (lines.length > 1 && lines[lines.length - 1] === "") lines.pop();
    let hit = null;
    lines.forEach((source, index) => {
      const number = index + 1;
      const row = text("div", "line");
      if (number === o.line) {
        row.dataset.hit = "true";
        hit = row;
      }
      // Clicking a line number is how a comment is left, as it is on a diff: it becomes part
      // of the next message.
      const no = action(String(number), () => {
        askNote(row, `${file.path}:${number}`, (note) => {
          state.comments.push([file.path, number, note]);
          drawReview();
          o.redraw();
        });
      }, "no");
      no.title = t("Comment on this line");
      row.append(no);
      row.append(text("span", "src", source));
      code.append(row);
    });
    host.append(code);
    hit?.scrollIntoView?.({ block: "center" });
    colourLines(code, lines, file.path);
  }
  if (file.truncated) {
    const line = text("p", "empty");
    line.append(document.createTextNode(`${size(file.bytes - 512 * 1024)} ${t("not shown")}`));
    if (!PEER) line.append(" · ", action(t("Open in editor"), () => call("open_path", { thread: o.thread, path: file.path, reveal: false })));
    host.append(line);
  }
}

// A PDF or a Word file is untrusted input for a large parser, so it is parsed in viewer.html, a frame of the
// app's own with an opaque origin (no allow-same-origin: no storage, no parent, no IPC). It is
// handed the library's source and the file's bytes and answers with a page count (§4.7.1).
const FRAME_LIBRARIES = {
  pdf: (get) => Promise.all([get("pdfjs/pdf.min.mjs"), get("pdfjs/pdf.worker.min.mjs")])
    .then(([lib, worker]) => ({ lib, worker })),
  model: (get) => get("three/three-viewer.min.js").then((lib) => ({ lib })),
  pptx: (get) => get("pptx-renderer/aiden0z-pptx-renderer.browser.es.js").then((lib) => ({ lib })),
  xlsx: (get) => get("sheetjs/xlsx.mini.min.js").then((script) => ({ scripts: [script] })),
  docx: (get) => Promise.all([get("jszip/jszip.min.js"), get("docx-preview/docx-preview.min.js")])
    .then((scripts) => ({ scripts })),
};
const frameLibraries = {};
function frameLibrary(type) {
  frameLibraries[type] ??= FRAME_LIBRARIES[type]((name) => window.fetch(`vendor/${name}`).then((r) => r.text()));
  return frameLibraries[type];
}

function dataBytes(url) {
  const raw = atob(String(url).slice(String(url).indexOf(",") + 1));
  const bytes = new Uint8Array(raw.length);
  for (let i = 0; i < raw.length; i += 1) bytes[i] = raw.charCodeAt(i);
  return bytes.buffer;
}

function frameView(host, file, o, type) {
  const holder = text("div", "pdf-view");
  const note = text("p", "empty", t("Opening…"));
  holder.append(note);
  host.append(holder);
  const fallback = (why) => {
    note.textContent = "";
    note.append(document.createTextNode(`${why} · ${size(file.bytes)}`));
    if (!PEER) note.append(" · ", action(t("Open in editor"), () => call("open_path", { thread: o.thread, path: file.path, reveal: false })));
    holder.querySelectorAll?.("iframe").forEach((frame) => frame.remove());
  };
  (async () => {
    const [media, libs] = await Promise.all([
      quietly("tree_media", { thread: o.thread, path: file.path }),
      frameLibrary(type).catch(() => null),
    ]);
    if (!media?.data) return fallback(t("too large to preview"));
    if (!libs) return fallback(t("viewer did not load"));
    const frame = document.createElement("iframe");
    frame.className = "viewer-frame";
    frame.setAttribute("sandbox", "allow-scripts");
    frame.setAttribute("src", "viewer.html");
    const listen = (event) => {
      if (event.source !== frame.contentWindow) return;
      const message = event.data || {};
      if (message.kind === "ready") {
        const bytes = dataBytes(media.data);
        frame.contentWindow.postMessage({ kind: "open", type, name: file.path, ...libs, bytes }, "*", [bytes]);
      } else if (message.kind === "opened") {
        note.remove();
      } else if (message.kind === "error") {
        window.removeEventListener("message", listen);
        fallback(t("could not be read"));
      }
    };
    window.addEventListener("message", listen);
    holder.append(frame);
  })();
}

function drawHits(host) {
  const tree = state.tree;
  if (tree.hits === null) {
    host.append(text("p", "empty", t("Content search needs a git repository.")));
    return;
  }
  if (!tree.hits.length) {
    host.append(text("p", "empty", t("Nothing found.")));
    return;
  }
  for (const hit of tree.hits) {
    const row = text("div", "hit");
    row.dataset.path = hit.path;
    row.append(drawn("file"));
    row.append(text("span", "name", hit.line ? `${hit.path}:${hit.line}` : hit.path));
    if (hit.text) row.append(text("div", "text", hit.text));
    row.addEventListener("click", () => openFile(hit.path, hit.line ?? null));
    host.append(row);
  }
}

async function search() {
  const tree = state.tree;
  const query = tree.query.trim();
  const asked = ++tree.asked;
  if (query.length < 2) {
    tree.hits = undefined;
    if (!tree.file) drawTreeRows();
    return;
  }
  const hits = await quietly("tree_find", { thread: tree.thread, query, by: tree.by, limit: 200 });
  // A newer query has been typed since: its answer is the one that counts.
  if (asked !== tree.asked || state.tree !== tree) return;
  tree.hits = hits;
  // The results take the viewer's place, and with it the width it was given.
  if (tree.file) {
    tree.file = null;
    tree.stale = null;
    tree.wide = false;
    widen();
  }
  drawTreeRows();
}

el("tree-search").addEventListener("input", (event) => {
  state.tree.query = event.target.value;
  clearTimeout(state.tree.timer);
  state.tree.timer = setTimeout(search, 150);
});
for (const button of document.querySelectorAll(".by")) {
  button.addEventListener("click", () => {
    if (button.disabled) return;
    state.tree.by = button.dataset.by;
    drawBy();
    search();
  });
}
el("files-refresh").append(drawn("refresh"));
el("files-refresh").addEventListener("click", () => drawFiles(true));

// The tree answers the keys a file list does.
el("tree").addEventListener("keydown", (event) => {
  const tree = state.tree;
  const rows = tree.visible;
  if (!rows.length || tree.file) return;
  const at = Math.max(0, rows.findIndex((entry) => entry.path === tree.cursor));
  const entry = rows[at];
  const move = (index) => {
    tree.cursor = rows[Math.min(rows.length - 1, Math.max(0, index))].path;
    drawTreeRows();
  };
  const open = entry.kind === "dir" && tree.open.has(entry.path);
  if (event.key === "ArrowDown") move(at + 1);
  else if (event.key === "ArrowUp") move(at - 1);
  else if (event.key === "ArrowRight" && entry.kind === "dir") {
    if (open) move(at + 1);
    else toggleDir(entry.path, true);
  } else if (event.key === "ArrowLeft") {
    if (open) toggleDir(entry.path, false);
    else if (entry.path.includes("/")) {
      tree.cursor = entry.path.slice(0, entry.path.lastIndexOf("/"));
      drawTreeRows();
    }
  } else if (event.key === "Enter") choose(entry);
  else return;
  event.preventDefault();
});

document.addEventListener("keydown", (event) => {
  if (!filesShown()) return;
  const typing = ["INPUT", "TEXTAREA"].includes(event.target?.tagName);
  if (event.key === "/" && !typing && !event.metaKey && !event.ctrlKey) {
    event.preventDefault();
    el("tree-search").focus?.();
  } else if (event.key === "Escape" && state.tree.file && event.target !== el("message")) {
    closeFile();
  }
});

/// Changes, in the working tree's own scope, opened at one file.
async function openChangesAt(path) {
  showPane("changes");
  state.scope = "unstaged";
  for (const other of document.querySelectorAll(".scope")) {
    other.setAttribute("aria-selected", String(other.dataset.scope === "unstaged"));
  }
  const thread = await readThread(state.thread);
  if (!thread) return;
  await drawChanges(thread);
  const row = Array.from(el("files").querySelectorAll(".file")).find((file) => file.dataset.path === path);
  if (row) press(row);
}

// Layout --------------------------------------------------------------------
/// Drags an edge. The move is followed on the window, not on the handle alone, and a shield
/// covers the window while it lasts: a pane under the pointer — the browser's canvas, the
/// simulator's stream, a file's preview frame — would otherwise take the pointer from the
/// handle, and in the window's WebKit that left the edge where it was.
function dragEdge(handle, event, onMove, onEnd) {
  if (event.button !== 0) return;
  event.preventDefault();
  try {
    handle.setPointerCapture?.(event.pointerId);
  } catch {}
  handle.classList?.add("active");
  document.body.classList?.add("resizing");
  const shield = document.createElement("div");
  shield.className = "drag-shield";
  document.body.append(shield);
  let done = false;
  // A button let go outside the window sends no up: the next move without it ends the drag.
  const move = (moved) => (moved.buttons === 0 ? end() : onMove(moved));
  const end = () => {
    if (done) return;
    done = true;
    for (const [type, fn] of listeners) window.removeEventListener(type, fn, true);
    shield.remove();
    handle.classList?.remove("active");
    document.body.classList?.remove("resizing");
    onEnd?.();
  };
  const listeners = [
    ["pointermove", move], ["mousemove", move],
    ["pointerup", end], ["mouseup", end], ["pointercancel", end], ["blur", end],
  ];
  for (const [type, fn] of listeners) window.addEventListener(type, fn, true);
}

// Both panels are as wide as they were last dragged, in this window only. Neither may squeeze
// the conversation below a readable column, whichever one is dragged.
const WIDTHS = {
  left: { handle: "sidebar-resizer", initial: 260, min: 180, max: 480 },
  // Wide enough for the board's four lanes side by side; the conversation's column still bounds it.
  right: { handle: "side-resizer", initial: 320, min: 240, max: 1100 },
  // The thread column takes its width from the body alone; the panels keep theirs.
  thread: { handle: "member-resizer", initial: 380, min: 280, max: Infinity },
};
const CONVERSATION = 360;
const widths = (() => {
  const stored = remembered("widths");
  return {
    left: Number.isFinite(stored?.left) ? stored.left : null,
    right: Number.isFinite(stored?.right) ? stored.right : null,
    thread: Number.isFinite(stored?.thread) ? stored.thread : null,
  };
})();

function widthOf(which) {
  return widths[which] ?? WIDTHS[which].initial;
}
function clampWidth(which, px) {
  if (which === "thread") {
    // At most 60% of the centre, and the body keeps a readable column.
    const centre = (window.innerWidth || 1440) - widthOf("left") - widthOf("right");
    const room = Math.min(Math.round(centre * 0.6), centre - CONVERSATION);
    return Math.round(Math.max(WIDTHS.thread.min, Math.min(room, px)));
  }
  const { min, max } = WIDTHS[which];
  const other = widthOf(which === "left" ? "right" : "left");
  const room = (window.innerWidth || Infinity) - other - CONVERSATION;
  return Math.round(Math.max(min, Math.min(max, room, px)));
}
function applyWidth(which) {
  const px = widths[which];
  const style = el("app").style;
  if (px === null) style.removeProperty(`--${which}`);
  else style.setProperty(`--${which}`, `${px}px`);
  el(WIDTHS[which].handle).setAttribute("aria-valuenow", String(widthOf(which)));
  // Giving a panel more room takes it from the body, and the thread column with it.
  if (which !== "thread" && widths.thread !== null) {
    widths.thread = clampWidth("thread", widths.thread);
    style.setProperty("--thread", `${widths.thread}px`);
  }
}
function setWidth(which, px) {
  widths[which] = px === null ? null : clampWidth(which, px);
  applyWidth(which);
  remember("widths", widths);
}

for (const which of Object.keys(WIDTHS)) {
  const handle = el(WIDTHS[which].handle);
  handle.setAttribute("aria-valuemin", String(WIDTHS[which].min));
  handle.setAttribute("aria-valuemax", String(WIDTHS[which].max));
  applyWidth(which);
  handle.addEventListener("pointerdown", (event) => dragEdge(handle, event, (moved) => {
    const px = which === "left" ? moved.clientX
      : which === "right" ? window.innerWidth - moved.clientX
      : window.innerWidth - widthOf("right") - moved.clientX;
    widths[which] = clampWidth(which, px);
    applyWidth(which);
  }, () => remember("widths", widths)));
  handle.addEventListener("dblclick", () => setWidth(which, null));
  // The arrow keys move the edge the way it looks: Left narrows the sidebar and widens the pane.
  handle.addEventListener("keydown", (event) => {
    const step = event.shiftKey ? 64 : 16;
    const toward = { ArrowLeft: -step, ArrowRight: step }[event.key];
    if (toward === undefined) return;
    event.preventDefault();
    setWidth(which, widthOf(which) + (which === "left" ? toward : -toward));
  });
}
// A window made narrower keeps the conversation readable, as dragging does.
window.addEventListener?.("resize", () => {
  for (const which of Object.keys(WIDTHS)) {
    if (widths[which] !== null) {
      widths[which] = clampWidth(which, widths[which]);
      applyWidth(which);
    }
  }
  // The office's lines are placed from where its avatars are.
  drawWires();
});


/// While a file is read wide, the pane takes half the window for as long as it is open. The
/// width it was dragged to comes back when it closes, and a widening is never stored.
function widen() {
  if (!state.tree.wide) return applyWidth("right");
  const window_ = window.innerWidth || 1440;
  const room = window_ - widthOf("left") - CONVERSATION;
  const px = Math.max(widthOf("right"), Math.min(Math.round(window_ / 2), room));
  el("app").style.setProperty("--right", `${px}px`);
}

// Documents -----------------------------------------------------------------
// What a file is shown as besides its text (docs/conversation-tabs-design.md §4.7): Markdown
// rendered, a delimited file as a table, JSON as a tree. All of it is Orochi's own code over
// text it was already given, built from DOM nodes and never from markup.
const TABLE_ROWS = 500;

function viewKind(file) {
  if (file.binary || file.image) return null;
  if (isMarkdown(file.path)) return "markdown";
  if (/\.(csv|tsv)$/i.test(file.path)) return "table";
  if (/\.(json|jsonl|ndjson)$/i.test(file.path)) return "json";
  return null;
}

/// RFC 4180: quoted fields may hold the delimiter, quotes (doubled) and line breaks.
function parseDelimited(source, delimiter) {
  const rows = [];
  let row = [];
  let field = "";
  let quoted = false;
  const text_ = String(source ?? "").replace(/^﻿/, "");
  for (let i = 0; i < text_.length; i += 1) {
    const c = text_[i];
    if (quoted) {
      if (c === '"') {
        if (text_[i + 1] === '"') { field += '"'; i += 1; } else quoted = false;
      } else field += c;
    } else if (c === '"' && field === "") quoted = true;
    else if (c === delimiter) { row.push(field); field = ""; }
    else if (c === "\n" || c === "\r") {
      if (c === "\r" && text_[i + 1] === "\n") i += 1;
      row.push(field);
      field = "";
      if (row.length > 1 || row[0] !== "") rows.push(row);
      row = [];
    } else field += c;
  }
  if (field !== "" || row.length) {
    row.push(field);
    rows.push(row);
  }
  return rows;
}

function sniffDelimiter(source) {
  const head = String(source ?? "").split("\n").slice(0, 5).join("\n");
  const counts = [",", "\t", ";", "|"].map((d) => [d, head.split(d).length - 1]);
  return counts.sort((a, b) => b[1] - a[1])[0][1] ? counts[0][0] : ",";
}

const compareCells = (a, b) => {
  const x = Number(a);
  const y = Number(b);
  if (a !== "" && b !== "" && !Number.isNaN(x) && !Number.isNaN(y)) return x - y;
  return String(a).localeCompare(String(b));
};

function tableOf(host, rows, { truncated, note }) {
  const [head, ...data] = rows;
  const view = { sort: -1, up: true, filter: "", shown: TABLE_ROWS };
  const wrap = text("div", "table-view");
  const bar = text("div", "table-bar");
  const filter = text("input", "table-filter");
  filter.type = "search";
  filter.placeholder = t("Filter rows…");
  filter.setAttribute("aria-label", t("Filter rows…"));
  const counts = text("span", "table-count");
  bar.append(filter, counts);
  const scroller = text("div", "table-scroll");
  const table = text("table", "data");
  scroller.append(table);
  wrap.append(bar, scroller);
  const more = text("div", "table-more");
  wrap.append(more);
  const draw = () => {
    let list = data;
    const needle = view.filter.trim().toLowerCase();
    if (needle) list = list.filter((r) => r.some((c) => c.toLowerCase().includes(needle)));
    if (view.sort >= 0) {
      list = [...list].sort((a, b) => compareCells(a[view.sort] ?? "", b[view.sort] ?? "") * (view.up ? 1 : -1));
    }
    table.replaceChildren();
    const thead = text("thead");
    const tr = text("tr");
    tr.append(text("th", "n", "#"));
    head.forEach((name, column) => {
      const th = text("th", null, name);
      th.dataset.column = String(column);
      if (view.sort === column) {
        th.dataset.sort = view.up ? "up" : "down";
        th.append(drawn(view.up ? "chevron-up" : "chevron-down", "sort"));
      }
      th.addEventListener("click", () => {
        view.up = view.sort === column ? !view.up : true;
        view.sort = column;
        draw();
      });
      tr.append(th);
    });
    thead.append(tr);
    const tbody = text("tbody");
    list.slice(0, view.shown).forEach((r, index) => {
      const row = text("tr");
      row.className = "r";
      row.append(text("td", "n", String(index + 1)));
      head.forEach((_, column) => row.append(text("td", null, r[column] ?? "")));
      tbody.append(row);
    });
    table.append(thead, tbody);
    counts.textContent = `${list.length} ${t(list.length === 1 ? "row" : "rows")} · ${head.length} ${t("columns")}`;
    more.replaceChildren();
    if (list.length > view.shown) {
      more.append(action(`${t("Show more")} (${list.length - view.shown})`, () => {
        view.shown += TABLE_ROWS;
        draw();
      }));
    }
    if (truncated) more.append(text("p", "empty", note));
  };
  filter.addEventListener("input", () => {
    view.filter = filter.value;
    view.shown = TABLE_ROWS;
    draw();
  });
  draw();
  host.append(wrap);
}

function tableView(host, file) {
  const delimiter = /\.tsv$/i.test(file.path) ? "\t" : sniffDelimiter(file.text);
  // A file cut at the read limit ends mid-row: the last row is not trusted.
  const rows = parseDelimited(file.text, delimiter);
  if (file.truncated) rows.pop();
  if (!rows.length) {
    host.append(text("p", "empty", t("Nothing to show as a table.")));
    return;
  }
  tableOf(host, rows, { truncated: file.truncated, note: `${t("Only the first rows are shown")} (${size(file.bytes)})` });
}

function jsonLeaf(value) {
  const kind = value === null ? "null" : typeof value;
  const node = text("span", `json-leaf ${kind}`, kind === "string" ? JSON.stringify(value) : String(value));
  return node;
}

function jsonNode(value, key, open) {
  const branch = value !== null && typeof value === "object";
  const row = text("div", "json-row");
  const label = key === null ? null : text("span", "json-key", `${key}: `);
  if (!branch) {
    if (label) row.append(label);
    row.append(jsonLeaf(value));
    return row;
  }
  const entries = Array.isArray(value) ? value.map((v, i) => [i, v]) : Object.entries(value);
  const toggle = text("button", "json-toggle");
  toggle.type = "button";
  row.append(toggle);
  if (label) row.append(label);
  row.append(text("span", "json-summary", Array.isArray(value) ? `[${entries.length}]` : `{${entries.length}}`));
  const children = text("div", "json-children");
  let filled = false;
  const set = (on) => {
    toggle.replaceChildren(drawn(on ? "chevron-down" : "chevron-right", "fold"));
    toggle.setAttribute("aria-expanded", String(on));
    children.hidden = !on;
    if (on && !filled) {
      filled = true;
      entries.slice(0, 200).forEach(([k, v]) => children.append(jsonNode(v, k, false)));
      if (entries.length > 200) children.append(text("div", "json-more", `${entries.length - 200} ${t("more")}`));
    }
  };
  toggle.addEventListener("click", () => set(children.hidden));
  const wrap = text("div", "json-branch");
  wrap.append(row, children);
  set(open);
  return wrap;
}

function jsonView(host, file) {
  let value;
  const lines = file.text.split("\n").filter((l) => l.trim());
  try {
    value = /\.(jsonl|ndjson)$/i.test(file.path) ? lines.map((l) => JSON.parse(l)) : JSON.parse(file.text);
  } catch {
    // A file cut at the limit, or not JSON at all: its text is what there is to read.
    return false;
  }
  // Lines of the same few keys are a table already.
  if (Array.isArray(value) && value.length && value.every((v) => v && typeof v === "object" && !Array.isArray(v))) {
    const keys = [...new Set(value.flatMap((v) => Object.keys(v)))].slice(0, 40);
    if (keys.length && /\.(jsonl|ndjson)$/i.test(file.path)) {
      const cell = (v) => (v === undefined ? "" : typeof v === "object" && v !== null ? JSON.stringify(v) : String(v));
      tableOf(host, [keys, ...value.map((v) => keys.map((k) => cell(v[k])))], { truncated: false, note: "" });
      return true;
    }
  }
  const tree = text("div", "json-tree");
  tree.append(jsonNode(value, null, true));
  host.append(tree);
  return true;
}

/// A file drawn as what it is, or false to leave it as text.
function documentView(host, file) {
  const kind = viewKind(file);
  if (kind === "markdown") {
    const rendered = text("div", "rendered");
    rendered.append(markdown(file.text));
    host.append(rendered);
    return true;
  }
  if (kind === "table") {
    tableView(host, file);
    return true;
  }
  if (kind === "json") return jsonView(host, file);
  return false;
}

const viewToggleLabel = (file, source) => {
  const kind = viewKind(file);
  if (kind === "table") return source ? t("Table") : t("Source");
  if (kind === "json") return source ? t("Tree") : t("Source");
  return source ? t("Rendered") : t("Source");
};

// Media ---------------------------------------------------------------------
// Pictures, recordings and sound a conversation produced (docs/conversation-tabs-design.md §4).
// The bytes are files beside the store, answered by the `orochi-media` scheme by thread and
// hash; the page only ever shows them through <img>, <video> and <audio>.
const MEDIA_BASE = (window.navigator?.userAgent || "").includes("Windows")
  ? "http://orochi-media.localhost"
  : "orochi-media://localhost";
const mediaUrl = (thread, sha) => `${MEDIA_BASE}/${PEER ? `peer/${PEER.key}/` : ""}${thread}/${sha}`;

/// The element that plays or shows one piece of media, or a note when its bytes are gone.
function mediaElement(d, thread) {
  if (!d.kept) return text("p", "empty", t("no longer kept"));
  const src = mediaUrl(thread, d.sha);
  let node;
  if (d.kind === "video") {
    node = document.createElement("video");
    node.setAttribute("controls", "");
    node.setAttribute("preload", "metadata");
    node.muted = true;
  } else if (d.kind === "audio") {
    node = document.createElement("audio");
    node.setAttribute("controls", "");
    node.setAttribute("preload", "metadata");
  } else {
    node = document.createElement("img");
    node.setAttribute("loading", "lazy");
    node.setAttribute("alt", d.name);
  }
  node.className = `media-${d.kind}`;
  node.setAttribute("src", src);
  return node;
}

/// A piece of media in the conversation, under what produced it. Clicking opens it in a tab.
function mediaFigure(item, thread) {
  return carried(`media\n${thread}\n${item.seq}\n${JSON.stringify(item.data)}`, () => makeMediaFigure(item, thread));
}
function makeMediaFigure(item, thread) {
  const d = item.data || {};
  const figure = text("figure", "media-card");
  figure.dataset.sha = d.sha || "";
  const body = mediaElement(d, thread);
  if (d.kept) body.addEventListener("click", () => openMediaTab(d));
  figure.append(body);
  // What the agent said it is, when it handed the file over (`share_file`'s caption).
  if (d.caption) figure.append(text("figcaption", "media-said", d.caption));
  const caption = text("figcaption", null, `${d.name || ""} · ${d.mime || ""} · ${size(d.bytes || 0)}`);
  figure.append(caption);
  return figure;
}

/// Every piece of media in the conversation in view, in the order it appeared.
function threadMedia() {
  const seen = new Set();
  const out = [];
  for (const item of state.view?.items || []) {
    const found = item.kind === "media" ? [item.data] : item.kind === "user_message" ? sentFiles(item) : [];
    for (const d of found) {
      if (!d?.sha || seen.has(d.sha)) continue;
      seen.add(d.sha);
      out.push(d);
    }
  }
  return out;
}

function openMediaTab(d) {
  if (!tabs.thread || !d?.sha) return;
  const existing = tabs.order.find((id) => tabs.tabs[id]?.sha === d.sha);
  if (existing) return showTab(existing);
  if (tabs.order.length >= TAB_LIMIT) {
    report(`${t("Tabs are full")} (${TAB_LIMIT})`);
    return;
  }
  const id = `m${++tabs.seq}`;
  tabs.order.push(id);
  tabs.tabs[id] = { kind: "media", sha: d.sha, name: d.name, mime: d.mime, media: d.kind, bytes: d.bytes, kept: d.kept };
  showTab(id);
}

function drawMediaTab(id, panel) {
  const tab = tabs.tabs[id];
  const thread = tabs.thread;
  panel.replaceChildren();
  const all = threadMedia();
  const at = all.findIndex((d) => d.sha === tab.sha);
  const head = text("div", "viewer-head");
  head.append(text("span", "crumbs", tab.name));
  panel.append(head);
  const bar = text("div", "viewer-actions");
  const go = (step) => {
    const next = all[at + step];
    if (!next) return;
    Object.assign(tab, { sha: next.sha, name: next.name, mime: next.mime, media: next.kind, bytes: next.bytes, kept: next.kept });
    persistTabs();
    drawTabs();
    drawMediaTab(id, panel);
  };
  const prev = action(t("Previous"), () => go(-1));
  const next = action(t("Next"), () => go(1));
  if (at <= 0) prev.disabled = true;
  if (at < 0 || at >= all.length - 1) next.disabled = true;
  bar.append(prev, next);
  const body = text("div", "media-stage");
  body.dataset.fit = "true";
  if (tab.media === "image") {
    bar.append(action(t("Actual size"), () => {
      body.dataset.fit = body.dataset.fit === "true" ? "false" : "true";
    }));
  }
  bar.append(text("span", "media-meta", `${tab.mime} · ${size(tab.bytes || 0)}${at >= 0 ? ` · ${at + 1}/${all.length}` : ""}`));
  panel.append(bar);
  body.append(mediaElement({ ...tab, kind: tab.media, sha: tab.sha, kept: tab.kept !== false }, thread));
  panel.append(body);
}

// Terminal -------------------------------------------------------------------
// A shell in a tab (docs/conversation-tabs-design.md §3.4). The shell is a PTY the core side
// of this window started in the conversation's folder; xterm.js draws it. What it prints lives
// in xterm's scrollback and nowhere else, and only the person's keystrokes reach it.
const TERMINALS_PER_THREAD = 6;
// Shells outlive switching to another conversation (a dev server should not die because
// something else was looked at); the tab's panel is rebuilt around the same xterm.
const shells = new Map();
let xtermReady = null;
let exitHeard = false;

function loadXterm() {
  if (window.Terminal && window.FitAddon) return Promise.resolve();
  xtermReady ??= new Promise((resolve, reject) => {
    const host = document.head || document.body || el("app");
    const add = (node) => host.append(node);
    const css = document.createElement("link");
    css.setAttribute("rel", "stylesheet");
    css.setAttribute("href", "vendor/xterm/xterm.css");
    add(css);
    const script = (src) => new Promise((done, fail) => {
      const node = document.createElement("script");
      node.setAttribute("src", src);
      node.onload = done;
      node.onerror = () => fail(new Error(`${src} did not load`));
      add(node);
    });
    script("vendor/xterm/xterm.js").then(() => script("vendor/xterm/addon-fit.js")).then(resolve, reject);
  });
  return xtermReady;
}

function termTheme() {
  const style = window.getComputedStyle?.(document.documentElement);
  const read = (name, fallback) => style?.getPropertyValue?.(name)?.trim() || fallback;
  return {
    background: read("--bg", "#121212"),
    foreground: read("--text", "#f5f5f5"),
    cursor: read("--brand", "#f5f5f5"),
  };
}

function listenForExit() {
  if (exitHeard) return;
  const listen = window.__TAURI__?.event?.listen;
  if (!listen) return;
  exitHeard = true;
  listen("term-exit", (event) => {
    const { id, code } = event.payload || {};
    for (const entry of shells.values()) {
      if (entry.sid !== id) continue;
      entry.sid = null;
      entry.exited = true;
      const how = code === null || code === undefined ? "the shell ended" : `exited with code ${code}`;
      entry.term?.write(`\r\n\x1b[2m[${t(how)} — ${t("press Enter to start another")}]\x1b[0m\r\n`);
    }
  });
}

async function connectShell(entry) {
  const Channel = window.__TAURI__?.core?.Channel;
  const channel = Channel ? new Channel() : { onmessage: null };
  channel.onmessage = (bytes) => entry.term.write(new Uint8Array(bytes));
  let opened;
  try {
    opened = await invoke("term_open", { thread: entry.thread, cols: entry.term.cols, rows: entry.term.rows, onData: channel });
  } catch (error) {
    // Said in the tab it belongs to: on the window's notice line a restored tab's failure reads
    // as the window's own, with nothing to say which tab or conversation it came from.
    entry.exited = true;
    entry.term.write(`\x1b[2m[${t("no shell could start")}: ${String(error)} — ${t("press Enter to try again")}]\x1b[0m\r\n`);
    return;
  }
  entry.sid = opened.id;
  entry.exited = false;
  // A command the person pressed Run on, typed as they would have: each line and Enter.
  const asked = pendingRuns.get(`${entry.thread}:${entry.id}`);
  if (asked) {
    pendingRuns.delete(`${entry.thread}:${entry.id}`);
    sendTyped(entry, asked.replace(/\n/g, "\r") + "\r");
  }
  const tab = tabs.tabs[entry.id];
  if (tab && tabs.thread === entry.thread && tab.title !== opened.shell) {
    tab.title = opened.shell;
    persistTabs();
    drawTabs();
  }
}

function fitShell(entry) {
  if (!entry.term || !entry.fit) return;
  try {
    entry.fit.fit();
  } catch {
    // A hidden panel has no size to fit to; it is fitted when it is shown.
    return;
  }
  if (entry.sid) quietly("term_resize", { id: entry.sid, cols: entry.term.cols, rows: entry.term.rows });
}

async function startTerminal(id, panel) {
  const thread = tabs.thread;
  const key = `${thread}:${id}`;
  const existing = shells.get(key);
  if (existing) {
    panel.append(existing.host);
    fitShell(existing);
    return;
  }
  const host = text("div", "term-host");
  panel.append(host);
  const entry = { id, thread, host, term: null, fit: null, sid: null, exited: false };
  shells.set(key, entry);
  listenForExit();
  try {
    await loadXterm();
  } catch (error) {
    host.append(text("p", "empty", String(error.message || error)));
    return;
  }
  if (shells.get(key) !== entry) return;
  const term = new window.Terminal({
    cursorBlink: true,
    fontSize: 13,
    scrollback: 10000,
    fontFamily: 'ui-monospace, "SF Mono", Menlo, monospace',
    theme: termTheme(),
  });
  const fit = new window.FitAddon.FitAddon();
  term.loadAddon(fit);
  term.open(host);
  Object.assign(entry, { term, fit });
  fitShell(entry);
  term.onData((data) => {
    if (entry.exited && (data === "\r" || data === "\n")) {
      entry.exited = false;
      connectShell(entry);
    } else if (entry.sid) {
      sendTyped(entry, data);
    }
  });
  if (window.ResizeObserver) new window.ResizeObserver(() => fitShell(entry)).observe(host);
  if (tabs.tabs[id]?.restored) {
    delete tabs.tabs[id].restored;
    term.write(`\x1b[2m${t("restored — the shell was started again")}\x1b[0m\r\n`);
  }
  await connectShell(entry);
  if (tabs.active === id && tabs.thread === thread) term.focus?.();
}

function focusShell(id) {
  const entry = shells.get(`${tabs.thread}:${id}`);
  if (!entry) return;
  fitShell(entry);
  entry.term?.focus?.();
}

/// Keys go to the shell in the order they were typed. Each `invoke` is a request of its own and
/// two in flight may arrive either way round (measured in the real window: `ls -la && echo x`
/// reached the shell scrambled), so one is sent at a time and what is typed meanwhile goes with
/// the next.
function sendTyped(entry, data) {
  entry.typed = (entry.typed || "") + data;
  if (entry.typing) return;
  entry.typing = true;
  (async () => {
    while (entry.typed) {
      const chunk = entry.typed;
      entry.typed = "";
      await quietly("term_write", { id: entry.sid, data: chunk });
    }
    entry.typing = false;
  })();
}

function stopTerminal(id) {
  const key = `${tabs.thread}:${id}`;
  const entry = shells.get(key);
  if (!entry) return;
  shells.delete(key);
  if (entry.sid) quietly("term_close", { id: entry.sid });
  entry.term?.dispose?.();
  entry.host.remove();
}

function openTerminalTab() {
  if (!tabs.thread) return;
  const mine = tabs.order.filter((id) => tabs.tabs[id]?.kind === "terminal").length;
  if (mine >= TERMINALS_PER_THREAD) {
    report(`${t("Only this many terminals per conversation")} (${TERMINALS_PER_THREAD})`);
    return;
  }
  if (tabs.order.length >= TAB_LIMIT) {
    report(`${t("Tabs are full")} (${TAB_LIMIT})`);
    return;
  }
  const id = `t${++tabs.seq}`;
  tabs.order.push(id);
  tabs.tabs[id] = { kind: "terminal", title: t("Terminal") };
  showTab(id);
  return id;
}

// Browser ---------------------------------------------------------------------
// The person's own tab (docs/conversation-tabs-design.md §3.5.3): Chrome runs in the broker, not
// here, and this is a window onto it — the newest screencast frame on a canvas, and the person's
// mouse and keys sent back as input. Input methods work in a textarea of this window, where the
// system's IME is, and only the composed text is sent. Agents cannot reach this tab.
const BROWSERS_PER_THREAD = 3;
const browsers = new Map();
const VK = {
  Enter: 13, Backspace: 8, Tab: 9, Escape: 27, Delete: 46, Home: 36, End: 35, PageUp: 33, PageDown: 34,
  ArrowLeft: 37, ArrowUp: 38, ArrowRight: 39, ArrowDown: 40,
};

const viewCall = async (thread, tab, tool, args = {}) => {
  try {
    return { ok: await invoke("browser_call", { thread, tab, tool, args }) };
  } catch (error) {
    return { error: String(error) };
  }
};

/// What the address bar means: a web address as typed, or one that only lacks its scheme.
function addressOf(typed) {
  const value = String(typed || "").trim();
  if (!value) return null;
  if (/^[a-z][a-z0-9+.-]*:\/\//i.test(value)) return value;
  if (/^(localhost|127\.|\[::1\]|\d+\.\d+\.\d+\.\d+)/i.test(value)) return `http://${value}`;
  if (/^[^\s/]+\.[a-z]{2,}([/:?#].*)?$/i.test(value)) return `https://${value}`;
  // Anything else is what a browser's bar takes it for: words to search for.
  return `https://www.google.com/search?q=${encodeURIComponent(value)}`;
}

/// A browser's bar: back, forward and reload as icons, then the address in a pill. `nav` is
/// `{ back, forward, reload }`, each a function, or null where the page is not this tab's to move.
function browserChrome(nav) {
  const bar = text("div", "browser-bar");
  const group = text("div", "browser-nav");
  const button = (icon, title, run) => {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "browser-button";
    b.title = title;
    b.setAttribute("aria-label", title);
    b.append(drawn(icon));
    if (run) b.addEventListener("click", run);
    else b.disabled = true;
    group.append(b);
    return b;
  };
  const back = button("arrow-left", t("Back"), nav.back);
  const forward = button("arrow-right", t("Forward"), nav.forward);
  const reload = button("refresh", t("Reload"), nav.reload);
  const omnibox = text("div", "browser-omnibox");
  omnibox.append(drawn("globe"));
  const progress = text("div", "browser-progress");
  progress.dataset.loading = "false";
  bar.append(group, omnibox);
  return { bar, back, forward, reload, omnibox, progress };
}

function modifiersOf(event) {
  return (event.altKey ? 1 : 0) | (event.ctrlKey ? 2 : 0) | (event.metaKey ? 4 : 0) | (event.shiftKey ? 8 : 0);
}

function openBrowserTab(url = "", preview = null) {
  if (!tabs.thread) return;
  const mine = tabs.order.filter((id) => tabs.tabs[id]?.kind === "browser").length;
  if (mine >= BROWSERS_PER_THREAD) {
    report(`${t("Only this many browser tabs per conversation")} (${BROWSERS_PER_THREAD})`);
    return;
  }
  if (tabs.order.length >= TAB_LIMIT) {
    report(`${t("Tabs are full")} (${TAB_LIMIT})`);
    return;
  }
  const id = `b${++tabs.seq}`;
  tabs.order.push(id);
  tabs.tabs[id] = { kind: "browser", title: preview ? preview.split("/").pop() : t("Browser"), url, preview };
  showTab(id);
}

/// The person's mouse and keys on a canvas, sent as input one event at a time through `typed`.
/// `view()` is the size of the page in its own pixels; `allowed()` says whether input goes
/// anywhere now (an agent's page takes it only while the agent has handed the page over).
function wireInput(canvas, typing, typed, view, allowed = () => true) {
  const BUTTONS = ["left", "middle", "right"];
  // The frame is drawn whole inside the canvas's box, keeping its shape (`object-fit: contain`):
  // an agent's page is the size the agent's browser is, not the size of this pane, and stretched
  // to the pane it read as a distorted page. So a point is placed within the frame as drawn.
  const place = (event) => {
    const box = canvas.getBoundingClientRect?.() || {};
    const w = box.width || view().w;
    const h = box.height || view().h;
    // From the top, as a page is.
    const scale = Math.min(w / view().w, h / view().h);
    const left = (box.left || 0) + (w - view().w * scale) / 2;
    const top = box.top || 0;
    return {
      x: (event.clientX - left) / scale,
      y: (event.clientY - top) / scale,
    };
  };
  let moved = 0;
  const mouse = (kind, event, extra = {}) => typed({
    type: "mouse", kind, ...place(event), button: BUTTONS[event.button] || "left",
    buttons: event.buttons || 0, modifiers: modifiersOf(event), ...extra,
  });
  canvas.addEventListener("mousedown", (event) => {
    if (!allowed()) return;
    event.preventDefault();
    typing.focus?.();
    mouse("mousePressed", event, { clickCount: event.detail || 1, buttons: event.buttons || 1 });
  });
  canvas.addEventListener("mouseup", (event) => allowed() && mouse("mouseReleased", event, { clickCount: event.detail || 1, buttons: 0 }));
  canvas.addEventListener("mousemove", (event) => {
    if (!allowed()) return;
    // Chrome needs hover (menus, tooltips) but not every pixel of it.
    const now = Date.now();
    if (now - moved < 40) return;
    moved = now;
    mouse("mouseMoved", event, { button: event.buttons ? "left" : "none" });
  });
  canvas.addEventListener("wheel", (event) => {
    if (!allowed()) return;
    event.preventDefault();
    mouse("mouseWheel", event, { deltaX: event.deltaX, deltaY: event.deltaY, button: "none" });
  });
  canvas.addEventListener("contextmenu", (event) => event.preventDefault());
  // A key is the page's unless it is a ⌘ shortcut, which is the window's (§3.2).
  typing.addEventListener("keydown", (event) => {
    if (!allowed()) return;
    if (event.metaKey || (event.ctrlKey && event.key === "Tab")) return;
    if (event.isComposing || event.keyCode === 229) return;
    event.stopPropagation();
    event.preventDefault();
    const printable = event.key.length === 1 && !event.ctrlKey && !event.altKey;
    typed({
      type: "key", kind: printable ? "keyDown" : "rawKeyDown", key: event.key, code: event.code,
      vk: VK[event.key] || event.keyCode || 0, modifiers: modifiersOf(event), text: printable ? event.key : "",
    });
  });
  typing.addEventListener("keyup", (event) => {
    if (!allowed()) return;
    if (event.metaKey || event.isComposing || event.keyCode === 229) return;
    event.stopPropagation();
    typed({
      type: "key", kind: "keyUp", key: event.key, code: event.code,
      vk: VK[event.key] || event.keyCode || 0, modifiers: modifiersOf(event),
    });
  });
  typing.addEventListener("compositionupdate", (event) => {
    if (!allowed()) return;
    typed({ type: "ime", text: event.data || "", commit: false });
  });
  typing.addEventListener("compositionend", (event) => {
    if (!allowed()) return;
    typed({ type: "ime", text: event.data || "", commit: true });
    typing.value = "";
  });
  typing.addEventListener("paste", (event) => {
    if (!allowed()) return;
    const pasted = event.clipboardData?.getData?.("text/plain");
    if (!pasted) return;
    event.preventDefault();
    typed({ type: "text", text: pasted });
  });
}

/// A page's own alert, question or prompt, drawn over it and answered there.
function pageDialog(notice, send) {
  let drawn = null;
  return (dialog) => {
    const sign = dialog ? `${dialog.type}\n${dialog.message}` : null;
    // Drawn once: made again at every frame, a prompt lost what was being typed into it.
    if (sign === drawn) return;
    drawn = sign;
    notice.replaceChildren();
    notice.hidden = !dialog;
    if (!dialog) return;
    notice.append(text("span", null, dialog.message));
    const answer = document.createElement("input");
    if (dialog.type === "prompt") notice.append(answer);
    const respond = (accept) => send("view_dialog", { accept, text: answer.value || "" });
    const ok = text("button", "link", t("OK"));
    ok.type = "button";
    ok.addEventListener("click", () => respond(true));
    notice.append(ok);
    if (dialog.type !== "alert") {
      const no = text("button", "link", t("Cancel"));
      no.type = "button";
      no.addEventListener("click", () => respond(false));
      notice.append(no);
    }
  };
}

async function startBrowser(id, panel) {
  const thread = tabs.thread;
  const tab = tabs.tabs[id];
  const key = `${thread}:${id}`;
  const status = await call("browser_status");
  if (!tabs.panels.has(id) || tabs.panels.get(id) !== panel) return;
  if (!status?.enabled) {
    panel.append(text("p", "empty", t("The browser is off. Set `enabled = true` under [browser] in the configuration.")));
    return;
  }
  if (!status.chrome && !status.servo) {
    panel.append(text("p", "empty", t("The browser engine (orochi-servo) is not installed. Run setup (`orochi setup`) to download it, or build it with `mise run servo`.")));
    return;
  }
  const field = document.createElement("input");
  const view = text("div", "browser-view");
  const canvas = document.createElement("canvas");
  canvas.className = "browser-canvas";
  const typing = document.createElement("textarea");
  typing.className = "browser-typing";
  typing.setAttribute("aria-label", t("Page input"));
  const notice = text("div", "browser-dialog");
  notice.hidden = true;
  const entry = { id, thread, since: 0, alive: true, view: { w: 1024, h: 768 }, canvas, field, seenAt: Date.now(), sleeps: !tab.preview };
  browsers.set(key, entry);
  const send = (tool, args) => viewCall(thread, id, tool, args);
  // Input is sent one event at a time, in order: a mouse-down must not overtake a mouse-move,
  // nor a key-up its key-down (see sendTyped).
  let tail = Promise.resolve();
  const typed = (args) => (tail = tail.then(() => send("view_input", args)));
  const chrome = browserChrome({
    back: () => send("view_back"),
    forward: () => send("view_forward"),
    reload: () => send("view_reload"),
  });
  field.className = "browser-address";
  field.setAttribute("placeholder", t("Search or type a web address"));
  field.setAttribute("spellcheck", "false");
  field.setAttribute("autocomplete", "off");
  field.value = tab.url || "";
  // As in any browser: a click takes the whole address, Esc puts the page's back, ⌘L comes here.
  field.addEventListener("focus", () => field.select?.());
  field.addEventListener("keydown", (event) => {
    event.stopPropagation();
    if (event.isComposing) return;
    if (event.key === "Escape") {
      field.value = tab.url || "";
      typing.focus?.();
      return;
    }
    if (event.key !== "Enter") return;
    const address = addressOf(field.value);
    if (!address) return;
    tab.url = address;
    persistTabs();
    send("view_navigate", { url: address }).then((r) => r.error && report(r.error));
    typing.focus?.();
  });
  panel.addEventListener("keydown", (event) => {
    if ((event.metaKey || event.ctrlKey) && event.key === "l") {
      event.preventDefault?.();
      field.focus?.();
    }
  });
  chrome.omnibox.append(field);
  view.append(canvas, typing, notice);
  panel.append(chrome.bar, chrome.progress, view);

  const size = () => {
    const w = Math.round(view.clientWidth || 0) || 1024;
    const h = Math.round(view.clientHeight || 0) || 768;
    return { w, h };
  };
  const resize = async () => {
    entry.view = size();
    entry.since = 0;
    const r = await send("view_resize", {
      width: entry.view.w, height: entry.view.h, ratio: Math.min(2, window.devicePixelRatio || 1),
    });
    if (r.error) report(r.error);
  };
  if (typeof ResizeObserver === "function") {
    let timer = 0;
    new ResizeObserver(() => {
      clearTimeout(timer);
      timer = setTimeout(() => { if (entry.alive && !panel.hidden) resize(); }, 150);
    }).observe(view);
  }
  await resize();
  // A preview serves a file of this conversation's folder, and its tab loads nothing else.
  if (tab.preview) {
    const r = await send("view_preview", { path: tab.preview });
    if (r.error) report(r.error);
  } else if (tab.url) {
    const r = await send("view_open", { url: tab.url });
    if (r.error) report(r.error);
  }

  wireInput(canvas, typing, typed, () => entry.view);

  // Frames --------------------------------------------------------------------------
  const paint = (frame) => {
    const image = new Image();
    image.onload = () => {
      if (!entry.alive) return;
      canvas.width = image.width;
      canvas.height = image.height;
      canvas.getContext("2d").drawImage(image, 0, 0);
    };
    image.src = `data:image/jpeg;base64,${frame.jpeg}`;
  };
  const dialogs = pageDialog(notice, send);
  while (entry.alive && tabs.panels.get(id) === panel) {
    if (panel.hidden || outOfSight()) {
      await new Promise((resolve) => setTimeout(resolve, 400));
      continue;
    }
    entry.seenAt = Date.now();
    if (entry.asleep) {
      entry.asleep = false;
      entry.since = 0;
      await resize();
      if (tab.url) await send("view_open", { url: tab.url });
    }
    const r = await send("view_frame", { since: entry.since, width: entry.view.w, height: entry.view.h });
    if (r.error) {
      report(r.error);
      await new Promise((resolve) => setTimeout(resolve, 1500));
      continue;
    }
    const got = r.ok || {};
    if (got.frame) {
      entry.since = got.frame.seq;
      paint(got.frame);
    }
    if (got.url && document.activeElement !== field && field.value !== got.url) {
      field.value = got.url;
      tab.url = got.url;
    }
    if ("back" in got) chrome.back.disabled = !got.back;
    if ("forward" in got) chrome.forward.disabled = !got.forward;
    chrome.progress.dataset.loading = String(Boolean(got.loading));
    if (got.title && got.title !== tab.title) {
      tab.title = got.title;
      drawTabs();
    }
    setFavicon(id, got.favicon);
    dialogs(got.dialog || null);
    await new Promise((resolve) => setTimeout(resolve, 70));
  }
}

/// A tab that appears by itself opens beside what the person is looking at: the screen splits
/// and the new tab is shown on the other side, while the tab they were in and the side the keys
/// go to stay as they are. Where the screen is already split it joins the other side, marked
/// as new, without taking over what that side shows.
function addTabQuietly(prefix, tab) {
  if (!tabs.thread || tabs.order.length >= TAB_LIMIT) return null;
  const id = `${prefix}${++tabs.seq}`;
  tabs.order.push(id);
  if (tabs.groups.length === 1) {
    tabs.tabs[id] = { ...tab };
    tabs.groups.push({ ids: [id], active: id });
  } else {
    tabs.tabs[id] = { ...tab, fresh: true };
    tabs.groups[1].ids.push(id);
    if (!tabs.groups[1].active) tabs.groups[1].active = id;
  }
  layoutGroups();
  persistTabs();
  drawTabs();
  return id;
}

/// A simulator this conversation's agents drive gets its tab, once per device: a tab the person
/// closed stays closed until another one is taken. One some other project booted is listed in
/// the tab but opens nothing.
const seenSimulators = new Set();
const simulatorPanels = new WeakMap();
let askingSimulators = false;
setInterval(async () => {
  if (askingSimulators || !tabs.thread || outOfSight()) return;
  askingSimulators = true;
  try {
    const thread = tabs.thread;
    const shown = tabs.panels.get(tabs.order.find((id) => tabs.tabs[id]?.kind === "simulator"));
    const devices = await call("simulator_devices", { thread, driven: !(shown && !shown.hidden) });
    if (thread !== tabs.thread) return;
    const key = (d) => `${thread}\n${d.udid}`;
    const ours = (devices || []).filter((d) => d.state === "Booted" && d.mine);
    const live = new Set(ours.map(key));
    for (const seen of [...seenSimulators]) {
      if (seen.startsWith(`${thread}\n`) && !live.has(seen)) seenSimulators.delete(seen);
    }
    const fresh = ours.filter((d) => !seenSimulators.has(key(d)));
    for (const d of fresh) seenSimulators.add(key(d));
    const id = tabs.order.find((id) => tabs.tabs[id]?.kind === "simulator");
    const panel = tabs.panels.get(id);
    if (panel && !panel.hidden) {
      await simulatorPanels.get(panel)?.(devices);
    } else if (fresh.length && !id) {
      addTabQuietly("s", { kind: "simulator", title: t("Simulator") });
    }
  } catch {
    // No simulator tooling on this machine: nothing to announce.
  } finally {
    askingSimulators = false;
  }
}, 4000);

function openAgentBrowserTab(agent = null) {
  if (!tabs.thread) return;
  const existing = tabs.order.find((id) => tabs.tabs[id]?.watch && tabs.tabs[id].agent === agent);
  if (existing) {
    if (agent) tabs.tabs[existing].agent = agent;
    showTab(existing);
    return;
  }
  if (tabs.order.length >= TAB_LIMIT) {
    report(`${t("Tabs are full")} (${TAB_LIMIT})`);
    return;
  }
  const id = `w${++tabs.seq}`;
  tabs.order.push(id);
  tabs.tabs[id] = { kind: "browser", watch: true, title: t("Browser"), url: "", agent };
  showTab(id);
}

/// While a conversation works, ask now and then whether an agent wants to be seen or has
/// handed its page over, and bring that page up. Asking costs a call only while something is
/// working, so a window with no agent at work never starts the browser. An agent merely
/// holding a page opens the tab once: closing it sets aside every page listed then, as a
/// closed Simulator tab is, and only another agent's page, a show or a handover opens it again.
///
/// The broker lists every conversation's agents on this machine; only this conversation's own
/// (`mine`) are drawn in it. Another's handover is said as a notification, naming where it waits.
const announced = new Set();
const ownAgents = (listed) => (listed.ok?.agents || []).filter((agent) => agent.mine !== false);
const elsewhere = new Set();
const dismissedAgents = new Set();
let watchingAgents = false;
setInterval(async () => {
  if (watchingAgents || !state.thread || tabs.thread !== state.thread) return;
  const threads = state.projects.flatMap((p) => p.threads);
  const atWork = (th) => th?.status === "working" || th?.status === "background";
  if (!threads.some(atWork)) return;
  watchingAgents = true;
  const thread = state.thread;
  try {
    const status = await call("browser_status");
    if (!status?.enabled || (!status.chrome && !status.servo)) return;
    const listed = await viewCall(thread, "agents", "view_agents");
    // The answer is about the conversation that was asked for.
    if (state.thread !== thread || tabs.thread !== thread) return;
    const everyone = listed.ok?.agents || [];
    for (const agent of everyone) {
      const key = `${agent.scope}:handoff:${agent.handoff}`;
      const where = agent.mine === false && threads.find((th) => th.id === agent.thread);
      if (!agent.handoff || !where || announced.has(key)) continue;
      // Not `announced` for its own conversation: opened there, the page still comes up.
      announced.add(key);
      elsewhere.add(key);
      await call("notify", { title: t("Needs you"), body: `${where.title}: ${agent.handoff}`, sound: state.sound });
    }
    if (!atWork(threads.find((th) => th.id === thread))) return;
    const own = ownAgents(listed);
    const known = new Set(everyone.map((agent) => agent.scope));
    for (const scope of [...dismissedAgents]) if (!known.has(scope)) dismissedAgents.delete(scope);
    for (const page of own) {
      if (dismissedAgents.has(page.scope) || tabs.order.some((id) => tabs.tabs[id]?.agent === page.scope)) continue;
      if (tabs.order.filter((id) => tabs.tabs[id]?.kind === "browser").length >= BROWSERS_PER_THREAD) break;
      addTabQuietly("w", { kind: "browser", watch: true, title: page.title || readableUrl(page.url) || t("Browser"), url: "", agent: page.scope });
    }
    for (const agent of own) {
      const key = agent.handoff ? `${agent.scope}:handoff:${agent.handoff}` : agent.shown ? `${agent.scope}:shown` : null;
      if (!key || (announced.has(key) && !elsewhere.delete(key))) continue;
      announced.add(key);
      openAgentBrowserTab(agent.scope);
      if (agent.handoff && !(typeof document.hasFocus === "function" ? document.hasFocus() : true)) {
        await call("notify", { title: t("Needs you"), body: `${agent.label}: ${agent.handoff}`, sound: state.sound });
      }
    }
  } finally {
    watchingAgents = false;
  }
}, 2000);

/// An address as a person reads it. A sandbox's gateway address (`<port>-<sandbox>.localhost`)
/// is the port the server listens on, which is what the agent was told to start; the rest of
/// it is a hash nobody needs to read.
function readableUrl(url) {
  if (!url) return "";
  try {
    const parsed = new URL(url);
    const gateway = parsed.hostname.match(/^(\d+)-[a-z0-9-]+\.localhost$/);
    const host = gateway ? `localhost:${gateway[1]}` : parsed.host;
    const path = parsed.pathname === "/" ? "" : parsed.pathname;
    return `${host}${path}${parsed.search}` || url;
  } catch {
    return url;
  }
}

/// An agent's browser label is its session's name with the hash gone; a conversation's own
/// session is named after the thread (`t-42cad5-f040`), which names nobody.
function agentName(label) {
  return label && !/^t-[0-9a-f]+(-[0-9a-f]+)?$/.test(label) ? label : null;
}

/// The size an agent's page is given: its pane's, as any browser's page is its window's.
function watchedSize(wide, high) {
  if (!(wide >= 100 && high >= 100)) return null;
  return { width: Math.min(4000, Math.round(wide)), height: Math.min(4000, Math.round(high)) };
}

/// An agent's page: an ordinary browser that the person and the agent both use (the user's word,
/// 2026-12-25). Everything works as in a tab of their own at any time, and a line at the foot says
/// when the AI is at work in it. The broker has the agent wait while the person's hands are on it.
async function startWatch(id, panel) {
  const thread = tabs.thread;
  const tab = tabs.tabs[id];
  const status = await call("browser_status");
  if (!tabs.panels.has(id) || tabs.panels.get(id) !== panel) return;
  if (!status?.enabled || (!status.chrome && !status.servo)) {
    panel.append(text("p", "empty", t(status?.enabled
      ? "The browser engine (orochi-servo) is not installed. Run setup (`orochi setup`) to download it, or build it with `mise run servo`."
      : "The browser is off. Set `enabled = true` under [browser] in the configuration.")));
    return;
  }
  const send = (tool, args) => viewCall(thread, id, tool, args);
  const moving = (tool) => () => tab.agent && send(tool, { watch: tab.agent }).then((r) => r.error && report(r.error));
  const chrome = browserChrome({ back: moving("view_back"), forward: moving("view_forward"), reload: moving("view_reload") });
  const bar = chrome.bar;
  const address = document.createElement("input");
  address.className = "watch-url";
  address.setAttribute("aria-label", t("An agent's page"));
  address.setAttribute("spellcheck", "false");
  address.setAttribute("autocomplete", "off");
  address.addEventListener("focus", () => address.select?.());
  address.addEventListener("keydown", (event) => {
    event.stopPropagation();
    if (event.isComposing) return;
    if (event.key === "Escape") {
      address.value = readableUrl(address.title) || address.title;
      return;
    }
    if (event.key !== "Enter" || !tab.agent) return;
    const url = addressOf(address.value);
    if (!url) return;
    address.title = url;
    address.blur?.();
    send("view_navigate", { watch: tab.agent, url }).then((r) => r.error && report(r.error));
  });
  chrome.omnibox.append(address);
  const view = text("div", "browser-view");
  const canvas = document.createElement("canvas");
  canvas.className = "browser-canvas";
  const typing = document.createElement("textarea");
  typing.className = "browser-typing";
  typing.setAttribute("aria-label", t("Page input"));
  const note = text("p", "empty", t("No agent has a page open yet."));
  const notice = text("div", "browser-dialog");
  notice.hidden = true;
  // What the agent asks of the person stands above the page, never over what they are to fill in.
  const banner = text("div", "browser-asked");
  banner.hidden = true;
  const acting = text("div", "browser-acting", t("The AI is using this page"));
  acting.setAttribute("role", "status");
  acting.hidden = true;
  view.append(canvas, typing, note, notice, acting);
  panel.append(bar, chrome.progress, banner, view);
  const entry = { id, thread, alive: true, since: 0, watching: null, handoff: null, page: { w: 1024, h: 768 } };
  let tail = Promise.resolve();
  const typed = (args) => (tail = tail.then(() => send("view_input", { ...args, watch: entry.watching })));
  wireInput(canvas, typing, typed, () => entry.page, () => Boolean(entry.watching));
  const dialogs = pageDialog(notice, (tool, args) => send(tool, { ...args, watch: entry.watching }));
  const handBack = async () => {
    const r = await send("view_handoff_done", { watch: entry.watching });
    if (r.ok?.left) report(t("Kept. The agent has already ended its turn: tell it to go on."));
  };
  const showHandoff = (reason) => {
    if (reason === entry.handoff) return;
    entry.handoff = reason;
    banner.replaceChildren();
    banner.hidden = !reason;
    if (!reason) return;
    banner.append(text("span", null, reason));
    const done = text("button", "link", t("Done"));
    done.type = "button";
    done.addEventListener("click", handBack);
    banner.append(done);
    typing.focus?.();
  };
  browsers.set(`${thread}:${id}`, entry);
  const stopWatching = () => {
    if (entry.watching) send("view_unwatch", { watch: entry.watching });
    entry.watching = null;
    entry.since = 0;
    acting.hidden = true;
    dialogs(null);
    showHandoff(null);
  };
  entry.stop = stopWatching;
  const paint = (frame) => {
    const image = new Image();
    image.onload = () => {
      if (!entry.alive) return;
      canvas.width = image.width;
      canvas.height = image.height;
      canvas.getContext("2d").drawImage(image, 0, 0);
    };
    image.src = `data:image/jpeg;base64,${frame.jpeg}`;
  };
  let listedAt = 0;
  let agents = [];
  const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  while (entry.alive && tabs.panels.get(id) === panel) {
    if (panel.hidden || outOfSight()) {
      await pause(500);
      continue;
    }
    if (Date.now() - listedAt > 1500) {
      listedAt = Date.now();
      const listed = await send("view_agents");
      agents = ownAgents(listed);
      if (!tab.agent) tab.agent = agents[0]?.scope || null;
      const here = agents.find((agent) => agent.scope === tab.agent);
      note.hidden = Boolean(here);
      if (!here) {
        if (entry.watching) stopWatching();
        canvas.width = 0;
        await pause(500);
        continue;
      }
      if (document.activeElement !== address) {
        address.value = readableUrl(here?.url);
        address.title = here?.url || "";
      }
      // A tab is named by its page, as a browser's are.
      const named = here ? here.title || readableUrl(here.url) || agentName(here.label) || t("Browser") : t("Browser");
      setFavicon(id, here?.favicon);
      if (named !== tab.title) {
        tab.title = named;
        drawTabs();
      }
    }
    if (!tab.agent || !agents.some((page) => page.scope === tab.agent)) {
      await pause(500);
      continue;
    }
    if (entry.watching && entry.watching !== tab.agent) stopWatching();
    entry.watching = tab.agent;
    // The page takes the pane's size, once the pane is no longer being dragged.
    const size = watchedSize(view.clientWidth, view.clientHeight);
    const settled = size && entry.size && size.width === entry.size.width && size.height === entry.size.height;
    entry.size = size;
    const r = await send("view_frame", {
      watch: tab.agent, since: entry.since, ...(size || { width: 1024, height: 768 }), ...(settled ? { fit: true, ratio: Math.min(2, window.devicePixelRatio || 1) } : {}),
    });
    if (r.error) {
      // The agent's page went away between the list and the frame.
      listedAt = 0;
      entry.watching = null;
      await pause(500);
      continue;
    }
    if (r.ok?.frame) {
      entry.since = r.ok.frame.seq;
      const page = r.ok.page || r.ok.frame;
      entry.page = { w: page.width || entry.page.w, h: page.height || entry.page.h };
      paint(r.ok.frame);
    }
    if (r.ok && "back" in r.ok) chrome.back.disabled = !r.ok.back;
    if (r.ok && "forward" in r.ok) chrome.forward.disabled = !r.ok.forward;
    chrome.progress.dataset.loading = String(Boolean(r.ok?.loading));
    dialogs(r.ok?.dialog || null);
    showHandoff(r.ok?.handoff || null);
    acting.hidden = !r.ok?.acting;
    await pause(70);
  }
}

/// Each browser tab is a process of its own. One nobody has looked at for this long is closed
/// and opened again at its address when it is next shown; what was typed into it is lost, as in
/// any browser that puts tabs to sleep, so with memory to spare that is an hour away.
const TAB_SLEEPS = { plenty: 60 * 60000, tight: 10 * 60000, short: 60000 };
async function sleepTabs(now = Date.now()) {
  const unseen = [...browsers.values()].filter((entry) => entry.sleeps && !entry.asleep && now - entry.seenAt >= TAB_SLEEPS.short);
  if (!unseen.length) return;
  const after = TAB_SLEEPS[await quietly("memory_room", {})] || TAB_SLEEPS.plenty;
  for (const entry of unseen) {
    if (now - entry.seenAt < after || entry.asleep) continue;
    entry.asleep = true;
    viewCall(entry.thread, entry.id, "view_close");
  }
}
if (!PEER) setInterval(() => sleepTabs(), 30000);

function stopBrowser(id) {
  const key = `${tabs.thread}:${id}`;
  const entry = browsers.get(key);
  if (!entry) return;
  entry.alive = false;
  entry.stop?.();
  browsers.delete(key);
  if (!tabs.tabs[id]?.watch) viewCall(entry.thread, id, "view_close");
}

// Tabs ----------------------------------------------------------------------
// The centre column of a conversation is a row of tabs (docs/conversation-tabs-design.md §3):
// Chat is always the first and cannot be closed; the others are files now, and terminals,
// browsers and media as they are built. Which tabs a thread has is this window's own
// convenience, so it lives in this window's storage and nowhere else; what a tab shows is
// read when it is shown and never kept.
const TAB_LIMIT = 12;

// The screen is one or two sides (`groups`), each with its own row of tabs and the one it shows.
// `focus` is the side the keys go to and `active` the tab it shows. Every tab is on one side;
// a side with no tabs left is gone, and the chat is a tab like the others, though never closed.
const tabs = {
  thread: null, order: ["chat"], active: "chat", tabs: {}, panels: new Map(), seq: 0,
  groups: [{ ids: ["chat"], active: "chat" }], focus: 0, ratio: 0.5, wantSplit: 0, target: null,
};
const stripOf = (g) => el(g === 0 ? "doc-tabs" : "doc-tabs-2");

/// Orochi Brain is a conversation, not a workspace: its chat is no tab, it stays where it is, and
/// whatever is opened goes to a panel beside it that closes with its last tab (the user's word,
/// 2026-12-17, pointing at Dot). A thread keeps the editor's tabs and sides.
const chatPinned = () => el("app")?.dataset?.brain === "true" && !inWorkspace();

function pinChat() {
  if (!chatPinned()) return;
  const right = tabs.groups[1]?.ids || [];
  const others = tabs.order.filter((id) => id !== "chat");
  const ids = [...right.filter((id) => others.includes(id)), ...others.filter((id) => !right.includes(id))];
  const was = [tabs.groups[1]?.active, tabs.groups[0]?.active].find((id) => ids.includes(id));
  tabs.groups = [{ ids: ["chat"], active: "chat" }];
  if (ids.length) tabs.groups.push({ ids, active: was ?? ids[0] });
  const g = groupOf(tabs.active);
  tabs.focus = g >= 0 ? g : 0;
  tabs.active = tabs.groups[tabs.focus].active;
}

/// The Brain's panel: shown and hidden from the header, and with nothing in it, the button asks
/// what to open there.
function togglePanel() {
  if (!tabs.thread) return;
  if (tabs.groups.length < 2) {
    tabs.target = { g: 1, at: Date.now() };
    openNewMenu(el("panel-toggle"));
    return;
  }
  tabs.panelHidden = !tabs.panelHidden;
  if (tabs.panelHidden) {
    tabs.focus = 0;
    tabs.active = "chat";
  }
  layoutGroups();
  persistTabs();
  drawTabs();
}
const bodyOf = (g) => el(g === 0 ? "doc-body" : "doc-body-2");
const groupOf = (id) => tabs.groups.findIndex((group) => group.ids.includes(id));

function storedTabs(thread) {
  try {
    const saved = JSON.parse(localStorage.getItem(`tabs:${thread}`) || "null");
    if (!saved || !Array.isArray(saved.order) || typeof saved.tabs !== "object") return null;
    return saved;
  } catch {
    return null;
  }
}
function persistTabs() {
  if (!tabs.thread) return;
  remember(`tabs:${tabs.thread}`, {
    order: tabs.order, active: tabs.active, tabs: tabs.tabs, seq: tabs.seq,
    groups: tabs.groups, focus: tabs.focus, ratio: tabs.ratio, panelHidden: Boolean(tabs.panelHidden),
  });
}
function syncTabs(thread) {
  if (tabs.thread === thread) return;
  for (const panel of tabs.panels.values()) panel.remove();
  for (const panel of tabs.panels.values()) dropEditor(panel);
  tabs.panels.clear();
  tabs.thread = thread;
  const saved = storedTabs(thread);
  const known = new Set(["file", "media", "terminal", "browser", "simulator"]);
  tabs.tabs = inWorkspace() ? { chat: { kind: "terminal", title: t("Terminal") } } : {};
  tabs.order = ["chat"];
  tabs.seq = 0;
  tabs.ratio = 0.5;
  tabs.focus = 0;
  tabs.groups = [{ ids: ["chat"], active: "chat" }];
  if (saved) {
    for (const id of saved.order) {
      const tab = saved.tabs[id];
      if (id !== "chat" && tab && known.has(tab.kind)) {
        // A process cannot be restored: a terminal comes back as a new shell, and says so.
        if (tab.kind === "terminal") tab.restored = true;
        tabs.tabs[id] = tab;
        tabs.order.push(id);
      }
    }
    tabs.seq = Number(saved.seq) || tabs.order.length;
    const placed = new Set();
    const groups = (Array.isArray(saved.groups) ? saved.groups : []).slice(0, 2)
      .map((group) => ({
        ids: (group.ids || []).filter((id) => tabs.order.includes(id) && !placed.has(id) && placed.add(id)),
        active: group.active,
      }))
      .filter((group) => group.ids.length);
    if (!groups.length) groups.push({ ids: [], active: null });
    // What no side claims goes to the first, so nothing a person opened is lost.
    for (const id of tabs.order) if (!placed.has(id)) groups[0].ids.push(id);
    for (const group of groups) if (!group.ids.includes(group.active)) group.active = group.ids[0];
    if (!Array.isArray(saved.groups) && tabs.order.includes(saved.active)) groups[0].active = saved.active;
    tabs.groups = groups;
    tabs.focus = Math.max(0, Math.min(Number(saved.focus) || 0, groups.length - 1));
    tabs.ratio = clampRatio(Number(saved.ratio) || 0.5);
  }
  tabs.panelHidden = Boolean(saved?.panelHidden);
  tabs.wantSplit = 0;
  tabs.target = null;
  tabs.active = tabs.groups[tabs.focus].active;
  showTab(tabs.active);
}

/// A project's own checkout has a shell where a conversation has its chat.
const inWorkspace = () => String(tabs.thread || "").startsWith("ws:");

function tabTitle(id) {
  if (id === "chat") return t(inWorkspace() ? "Terminal" : "Chat");
  const tab = tabs.tabs[id];
  if (tab.kind === "terminal" || tab.kind === "browser" || tab.kind === "simulator") {
    return tab.title || t(tab.kind === "browser" ? "Browser" : tab.kind === "simulator" ? "Simulator" : "Terminal");
  }
  return tab.kind === "media" ? tab.name : tab.path.split("/").pop();
}

let draggedTab = null;

function drawTabs() {
  drawStrip(0);
  drawStrip(1);
}

// A browser tab's page icon, as a `data:` address the engine read from the page. Kept out of
// the stored tabs: it is the page's, and it is sent again by the time the tab draws.
const favicons = new Map();
function setFavicon(id, icon) {
  const key = `${tabs.thread}:${id}`;
  if ((favicons.get(key) || "") === (icon || "")) return;
  if (icon) favicons.set(key, icon);
  else favicons.delete(key);
  drawTabs();
}

function drawStrip(g) {
  const strip = stripOf(g);
  const group = tabs.groups[g];
  strip.replaceChildren();
  if (!group) return;
  strip.hidden = !tabs.thread || (chatPinned() && g === 0);
  if (strip.hidden) return;
  for (const id of group.ids) {
    const tab = tabs.tabs[id];
    const button = text("div", "doc-tab");
    button.setAttribute("role", "tab");
    button.setAttribute("aria-selected", String(id === group.active));
    button.dataset.tab = id;
    if (tab?.fresh) button.dataset.fresh = "true";
    // Two sides: the tab the keys go to is marked apart from the one the other side shows.
    if (tabs.groups.length === 2 && id === group.active) button.dataset.pane = g === tabs.focus ? "focus" : "shown";
    if (tab?.preview) button.dataset.preview = "true";
    if (tab?.dirty) button.dataset.dirty = "true";
    if (tab && tab.kind !== "terminal") button.title = tab.kind === "media" ? tab.name : tab.kind === "browser" ? tab.url || tab.title : tab.kind === "simulator" ? tab.title : tab.path;
    const favicon = tab?.kind === "browser" ? favicons.get(`${tabs.thread}:${id}`) : null;
    if (favicon) {
      const image = document.createElement("img");
      image.className = "icon favicon";
      image.alt = "";
      image.src = favicon;
      button.append(image);
    } else {
      const icon = id === "chat" ? (inWorkspace() ? "terminal" : "message") : { media: "eye", terminal: "terminal", browser: "globe", simulator: "phone" }[tab.kind] || "file";
      button.append(drawn(icon));
    }
    if (id === "chat") button.dataset.fixed = "true";
    button.append(text("span", "doc-name", tabTitle(id)));
    button.addEventListener("click", () => showTab(id));
    // Reached with the keyboard as a tab list is: one stop for the strip, arrows between tabs.
    button.setAttribute("tabindex", id === group.active ? "0" : "-1");
    button.addEventListener("keydown", (event) => {
      if (event.target !== button) return;
      const at = group.ids.indexOf(id);
      const to = { ArrowRight: at + 1, ArrowLeft: at - 1, Home: 0, End: group.ids.length - 1 }[event.key];
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault();
        showTab(id);
      } else if (to !== undefined && group.ids[to]) {
        event.preventDefault();
        showTab(group.ids[to]);
        Array.from(stripOf(g).querySelectorAll(".doc-tab")).find((other) => other.dataset.tab === group.ids[to])?.focus?.();
      } else if ((event.key === "Delete" || event.key === "Backspace") && id !== "chat") {
        event.preventDefault();
        closeTabAsking(id);
      }
    });
    menuOn(button, () => tabMenu(id, g));
    // A tab opened to have a look is replaced by the next look; touching it keeps it.
    button.addEventListener("dblclick", () => {
      if (tab?.preview) {
        tab.preview = false;
        persistTabs();
        drawTabs();
      }
    });
    // A tab is dragged to the other side, or sent there with its own button.
    button.setAttribute("draggable", "true");
    button.addEventListener("dragstart", (event) => {
      draggedTab = id;
      event.dataTransfer?.setData?.("text/plain", id);
      if (event.dataTransfer) event.dataTransfer.effectAllowed = "move";
    });
    button.addEventListener("dragend", () => { draggedTab = null; });
    const away = text("button", "doc-move", tabs.groups.length === 2 ? (g === 0 ? "⇥" : "⇤") : "⇥");
    away.type = "button";
    away.title = t("Move to the other side");
    away.setAttribute("aria-label", t("Move to the other side"));
    away.addEventListener("click", (event) => {
      event.stopPropagation();
      moveTab(id, g === 0 ? 1 : 0);
    });
    // The last tab of a side cannot be sent over a split that would only empty it.
    if (!chatPinned() && !(tabs.groups.length === 1 && group.ids.length < 2)) button.append(away);
    if (id !== "chat") {
      const close = text("button", "doc-close", "×");
      close.type = "button";
      close.setAttribute("aria-label", t("Close tab"));
      close.addEventListener("click", (event) => {
        event.stopPropagation();
        closeTabAsking(id);
      });
      button.append(close);
    }
    strip.append(button);
  }
  const add = text("button", "doc-new", "+");
  add.type = "button";
  if (g === 0) add.id = "doc-new";
  add.title = t("New tab");
  add.setAttribute("aria-label", t("New tab"));
  add.addEventListener("click", (event) => {
    event.stopPropagation();
    tabs.target = { g, at: Date.now() };
    openNewMenu(add);
  });
  strip.append(add);
  if (g === tabs.groups.length - 1 && !chatPinned()) {
    const split = text("button", "doc-split");
    split.type = "button";
    if (g === 0) split.id = "doc-split";
    split.append(drawn("columns"));
    split.title = tabs.groups.length === 2 ? t("Join the two sides") : t("Split view");
    split.setAttribute("aria-label", split.title);
    split.setAttribute("aria-pressed", String(tabs.groups.length === 2));
    split.addEventListener("click", (event) => {
      event.stopPropagation();
      toggleSplit();
    });
    strip.append(split);
  }
}

const clampRatio = (r) => Math.max(0.2, Math.min(0.8, Number.isFinite(r) ? r : 0.5));

/// What a tab draws into: the chat's own element, or its panel.
const elementOf = (id) => (id === "chat" && !inWorkspace() ? el("split") : tabs.panels.get(id));

/// Puts each side's tab on screen, in its own body, the left side a share of the width.
function layoutGroups() {
  pinChat();
  const pinned = chatPinned();
  if (pinned && tabs.panelHidden && tabs.focus === 1) {
    tabs.focus = 0;
    tabs.active = "chat";
  }
  const toggle = el("panel-toggle");
  if (toggle) {
    toggle.hidden = !pinned || !tabs.thread;
    const open = tabs.groups.length === 2 && !tabs.panelHidden;
    toggle.setAttribute("aria-pressed", String(open));
    toggle.title = t(open ? "Hide the side panel" : "Show the side panel");
    toggle.setAttribute("aria-label", toggle.title);
  }
  const two = tabs.groups.length === 2 && !(pinned && tabs.panelHidden);
  el("group-1").hidden = !two;
  el("pane-handle").hidden = !two;
  // With no conversation there is no chat to show: the base tab is a shell.
  el("split").hidden = inWorkspace();
  tabs.groups.forEach((group, g) => {
    if (group.active && (group.active !== "chat" || inWorkspace()) && !tabs.panels.has(group.active)) buildPanel(group.active);
    for (const id of group.ids) {
      const node = elementOf(id);
      if (!node) continue;
      if (node.parentNode !== bodyOf(g)) bodyOf(g).append(node);
      node.hidden = id !== group.active;
    }
    const side = el(`group-${g}`);
    side.style.flex = two && g === 0 ? `0 0 ${Math.round(tabs.ratio * 1000) / 10}%` : "1 1 0";
    if (two && g === tabs.focus) side.dataset.focus = "true";
    else if (side.dataset) delete side.dataset.focus;
  });
  el("pane-handle").setAttribute("aria-valuenow", String(Math.round(tabs.ratio * 100)));
}

/// Which tab each side shows, and which side has the keys, marked on the buttons as they are.
function markTabs() {
  for (const g of [0, 1]) {
    for (const button of stripOf(g).querySelectorAll(".doc-tab")) {
      const shown = tabs.groups[g]?.active === button.dataset.tab;
      if (tabs.groups.length === 2 && shown) button.dataset.pane = g === tabs.focus ? "focus" : "shown";
      else delete button.dataset.pane;
    }
  }
}

/// Pressing a side gives it the keys. The rows are not redrawn here: the button under the
/// pointer must still be there when the press ends, or its click is lost.
function focusGroup(g) {
  if (g === tabs.focus || !tabs.groups[g]) return;
  tabs.focus = g;
  tabs.active = tabs.groups[g].active;
  layoutGroups();
  markTabs();
  persistTabs();
}

/// Sends a tab to the other side, making one if there is only one, and a side with nothing left
/// is gone.
function moveTab(id, to) {
  const from = groupOf(id);
  if (from < 0 || to === from || to > 1) return;
  if (chatPinned()) return;
  if (!tabs.groups[to]) {
    if (tabs.groups[from].ids.length < 2) return;
    tabs.groups.push({ ids: [], active: null });
  }
  const source = tabs.groups[from];
  const target = tabs.groups[to];
  source.ids.splice(source.ids.indexOf(id), 1);
  if (source.active === id) source.active = source.ids[0] ?? null;
  target.ids.push(id);
  target.active = id;
  tabs.groups = tabs.groups.filter((group) => group.ids.length);
  tabs.focus = tabs.groups.indexOf(target);
  tabs.active = id;
  layoutGroups();
  if (tabs.tabs[id]?.kind === "terminal") focusShell(id);
  persistTabs();
  drawTabs();
}

/// Split view: the active tab goes to a side of its own, so the chat sits beside a tool or two
/// tools sit side by side; with nothing to put there it asks what to open. With two sides it
/// joins them again.
function toggleSplit() {
  if (!tabs.thread) return;
  if (chatPinned()) {
    togglePanel();
    return;
  }
  if (tabs.groups.length === 2) {
    const [left, right] = tabs.groups;
    left.ids.push(...right.ids);
    left.active = tabs.active;
    tabs.groups = [left];
    tabs.focus = 0;
    layoutGroups();
    persistTabs();
    drawTabs();
    return;
  }
  const movable = tabs.active !== "chat" ? tabs.active : tabs.groups[0].ids.find((id) => id !== "chat");
  if (!movable) {
    tabs.wantSplit = Date.now();
    openNewMenu();
    return;
  }
  moveTab(movable, 1);
}

function showTab(id) {
  if (!tabs.order.includes(id)) id = "chat";
  let g = groupOf(id);
  if (g < 0) {
    // A new tab: on the side asked for with its `+`, beside the chat when a split was asked
    // for, else where the keys are.
    const target = tabs.target;
    if (chatPinned() && id !== "chat") {
      if (tabs.groups.length === 1) tabs.groups.push({ ids: [], active: null });
      g = 1;
    } else if (tabs.wantSplit && Date.now() - tabs.wantSplit < 30000 && tabs.groups.length === 1) {
      tabs.groups.push({ ids: [], active: null });
      g = 1;
    } else if (target && Date.now() - target.at < 30000 && tabs.groups[target.g]) {
      g = target.g;
    } else {
      g = tabs.focus;
    }
    tabs.groups[g].ids.push(id);
  }
  tabs.wantSplit = 0;
  tabs.target = null;
  if (chatPinned() && g === 1) tabs.panelHidden = false;
  tabs.groups[g].active = id;
  tabs.focus = g;
  tabs.active = id;
  if (tabs.tabs[id]) delete tabs.tabs[id].fresh;
  layoutGroups();
  if (tabs.tabs[id]?.kind === "terminal") focusShell(id);
  persistTabs();
  drawTabs();
}

function closeTab(id) {
  const at = tabs.order.indexOf(id);
  if (at < 1) return;
  if (tabs.tabs[id]?.kind === "terminal") stopTerminal(id);
  if (tabs.tabs[id]?.kind === "browser") stopBrowser(id);
  const watched = tabs.tabs[id]?.watch && tabs.tabs[id].agent;
  if (watched) {
    dismissedAgents.add(watched);
    viewCall(tabs.thread, id, "view_close_page", { watch: watched }).then(({ error }) => {
      if (error) { dismissedAgents.delete(watched); report(error); }
    });
  }
  tabs.panels.get(id)?.remove();
  tabs.panels.delete(id);
  tabs.order.splice(at, 1);
  delete tabs.tabs[id];
  const g = groupOf(id);
  if (g >= 0) {
    const group = tabs.groups[g];
    const place = group.ids.indexOf(id);
    group.ids.splice(place, 1);
    if (group.active === id) group.active = group.ids[Math.min(place, group.ids.length - 1)] ?? null;
    if (!group.ids.length) {
      // The other side keeps the whole screen.
      tabs.groups.splice(g, 1);
      if (g < tabs.focus || tabs.focus >= tabs.groups.length) tabs.focus = Math.max(0, tabs.focus - 1);
    }
  }
  showTab(tabs.groups[tabs.focus].active);
}

/// Opens a file in a tab. `preview` is how a look is told from a keeper: one preview tab is
/// reused for the next look, unless it was kept.
function openFileTab(path, { line = null, preview = false } = {}) {
  if (!tabs.thread || !path) return;
  const existing = tabs.order.find((id) => tabs.tabs[id]?.path === path);
  if (existing) {
    tabs.tabs[existing].line = line;
    if (!preview) tabs.tabs[existing].preview = false;
    dropEditor(tabs.panels.get(existing));
    tabs.panels.get(existing)?.remove();
    tabs.panels.delete(existing);
    showTab(existing);
    return;
  }
  const reuse = preview ? tabs.order.find((id) => tabs.tabs[id]?.preview) : null;
  if (!reuse && tabs.order.length >= TAB_LIMIT) {
    report(`${t("Tabs are full")} (${TAB_LIMIT})`);
    return;
  }
  let id = reuse;
  if (reuse) {
    tabs.panels.get(reuse)?.remove();
    dropEditor(tabs.panels.get(reuse));
    tabs.panels.delete(reuse);
  } else {
    id = `f${++tabs.seq}`;
    tabs.order.push(id);
  }
  tabs.tabs[id] = { kind: "file", path, line, preview };
  showTab(id);
}

function buildPanel(id) {
  const tab = tabs.tabs[id];
  const panel = text("section", "doc-panel");
  panel.dataset.tab = id;
  bodyOf(Math.max(0, groupOf(id))).append(panel);
  tabs.panels.set(id, panel);
  if (tab.kind === "file") drawFileTab(id, panel, false);
  if (tab.kind === "media") drawMediaTab(id, panel);
  if (tab.kind === "terminal") startTerminal(id, panel);
  if (tab.kind === "browser") (tab.watch ? startWatch : startBrowser)(id, panel);
  if (tab.kind === "simulator") startSimulator(id, panel);
}

/// The iOS Simulator the agents drive, to look at: its screen as the helper streams it, never a
/// touch from here. Only one such tab per conversation.
function openSimulatorTab() {
  if (!tabs.thread) return;
  const existing = tabs.order.find((id) => tabs.tabs[id]?.kind === "simulator");
  if (existing) {
    showTab(existing);
    return;
  }
  if (tabs.order.length >= TAB_LIMIT) {
    report(`${t("Tabs are full")} (${TAB_LIMIT})`);
    return;
  }
  const id = `s${++tabs.seq}`;
  tabs.order.push(id);
  tabs.tabs[id] = { kind: "simulator", title: t("Simulator") };
  showTab(id);
}

async function startSimulator(id, panel) {
  const bar = text("div", "browser-bar");
  bar.append(text("span", "watch-label", t("Watching")));
  const choose = document.createElement("select");
  choose.className = "browser-address";
  choose.setAttribute("aria-label", t("Simulator"));
  const refresh = text("button", "link", t("Refresh"));
  refresh.type = "button";
  const mode = text("span", "watch-label", t("Screenshots · serve-sim is missing"));
  const install = text("button", "link", t("Enable live video and input"));
  install.type = "button";
  mode.hidden = install.hidden = true;
  const home = text("button", "link", t("Home"));
  home.type = "button";
  home.hidden = true;
  bar.append(choose, refresh, home, mode, install);
  const view = text("div", "simulator-view");
  const note = text("p", "empty", t("Looking for simulators…"));
  const frame = document.createElement("img");
  frame.className = "simulator-frame";
  frame.alt = t("Simulator");
  const device = deviceFrame(frame);
  device.hidden = true;
  view.append(note, device);
  panel.append(bar, view);
  // The bezel follows the picture: its proportions decide the frame's, and a turned device
  // turns the frame.
  let shape = "island";
  const fit = () => layoutDevice(device, view, frame, shape);
  if (typeof ResizeObserver === "function") new ResizeObserver(fit).observe(view);
  // A stream's picture has no load event in every engine: its size is looked for a few times.
  const settle = (tries = 20) => {
    fit();
    if (!alive() || device.hidden || frame.naturalWidth || tries <= 0) return;
    setTimeout(() => settle(tries - 1), 150);
  };
  frame.addEventListener("load", fit);
  const alive = () => tabs.panels.get(id) === panel;
  let watching = "";
  let elsewhere = false;
  let revision = 0;
  let list = "";
  let screenshots = false;
  let capturing = false;
  const say = (message) => {
    note.textContent = t(message);
    note.hidden = false;
    device.hidden = true;
    home.hidden = true;
  };
  // The person uses the simulator as they would the Simulator app: a click is a tap, a drag a
  // swipe, and what they type goes to it while the screen has the keys.
  const act = async (input) => {
    if (!watching) return;
    await call("simulator_input", { thread: tabs.thread, device: watching, input });
    if (screenshots && alive()) capture();
  };
  const at = (event) => {
    const box = frame.getBoundingClientRect?.();
    if (!box?.width || !box?.height) return null;
    const within = (v) => Math.min(1, Math.max(0, v));
    return [within((event.clientX - box.left) / box.width), within((event.clientY - box.top) / box.height)];
  };
  let down = null;
  frame.draggable = false;
  frame.tabIndex = 0;
  frame.title = t("Click and drag the screen to use it. Click it first to type.");
  frame.addEventListener("pointerdown", (event) => {
    if (event.button) return;
    const from = at(event);
    if (!from) return;
    event.preventDefault();
    frame.focus?.();
    frame.setPointerCapture?.(event.pointerId);
    down = { from, since: Date.now() };
  });
  frame.addEventListener("pointerup", (event) => {
    const to = at(event);
    if (!down || !to) return (down = null);
    const { from, since } = down;
    down = null;
    const moved = Math.hypot(to[0] - from[0], to[1] - from[1]) > 0.02;
    act({ kind: "gesture", from, to: moved ? to : from, ms: moved ? Math.min(2000, Math.max(80, Date.now() - since)) : 80 });
  });
  frame.addEventListener("pointercancel", () => (down = null));
  // Keys are gathered for a moment, so a word is one request and arrives in order.
  let typed = "";
  let typing = null;
  const type = (words) => {
    typed += words;
    clearTimeout(typing);
    typing = setTimeout(() => {
      const text = typed;
      typed = "";
      if (text) act({ kind: "text", text });
    }, 250);
  };
  frame.addEventListener("keydown", (event) => {
    if (event.metaKey || event.ctrlKey || event.altKey || event.isComposing) return;
    const key = event.key === "Enter" ? "\n" : event.key;
    if (key.length !== 1 && key !== "\n") return;
    event.preventDefault();
    type(key);
  });
  frame.addEventListener("paste", (event) => {
    const words = event.clipboardData?.getData?.("text/plain");
    if (!words) return;
    event.preventDefault();
    type(words.slice(0, 4096));
  });
  home.addEventListener("click", () => act({ kind: "home" }));
  const reveal = () => {
    device.hidden = false;
    home.hidden = false;
    note.hidden = true;
    settle();
  };
  const capture = async () => {
    if (capturing || !screenshots || panel.hidden) return;
    capturing = true;
    const current = revision;
    try {
      const source = await invoke("simulator_screenshot", { device: watching });
      if (!alive() || current !== revision) return;
      frame.src = source;
      reveal();
    } catch {
      if (alive() && current === revision) say("Could not capture the simulator screen.");
    } finally {
      capturing = false;
    }
  };
  const show = async (device) => {
    const current = ++revision;
    watching = device;
    screenshots = false;
    mode.hidden = install.hidden = true;
    frame.onerror = null;
    frame.removeAttribute("src");
    if (!device) {
      say(elsewhere
        ? "No simulator is in use in this conversation. Choose one above to look at it."
        : "No simulator is booted. An agent boots one when it needs it.");
      return;
    }
    say("Starting the stream…");
    const watch = await call("simulator_watch", { device });
    if (!alive() || current !== revision) return;
    if (!watch) {
      say("Could not start the simulator stream.");
      return;
    }
    if (watch.screenshots) {
      screenshots = true;
      // An Android emulator is always looked at through screenshots; nothing is missing.
      mode.hidden = !!watch.android;
      install.hidden = !watch.can_install;
      await capture();
      return;
    }
    frame.onerror = () => {
      say("The stream ended. Choose Refresh to start it again.");
    };
    frame.src = `${watch.stream}${watch.stream.includes("?") ? "&" : "?"}t=${Date.now()}`;
    reveal();
  };
  const update = async (devices, force = false) => {
    if (!alive()) return;
    if (!devices) {
      if (!watching) say("Could not list simulators.");
      return;
    }
    const booted = devices.filter((device) => device.state === "Booted");
    // What the person picked stays; otherwise only a device this conversation's agents drive
    // is shown, never whichever another project happened to boot.
    const chosen = booted.find((device) => device.udid === watching) || booted.find((device) => device.mine);
    elsewhere = booted.length > 0;
    const next = chosen?.udid || "";
    if (chosen && deviceShape(chosen) !== shape) {
      shape = deviceShape(chosen);
      fit();
    }
    const key = JSON.stringify(devices);
    if (list !== key) {
      list = key;
      choose.replaceChildren();
      if (!next) {
        const placeholder = document.createElement("option");
        placeholder.value = "";
        placeholder.textContent = t(booted.length ? "None in this conversation" : "No simulator is booted.");
        choose.append(placeholder);
      }
      for (const device of devices) {
        const option = document.createElement("option");
        option.value = device.udid;
        const where = device.state !== "Booted" ? ` – ${t("not booted")}` : device.driven_in && !device.mine ? ` – ${t("in use elsewhere")}` : "";
        option.textContent = `${device.name} (${device.runtime})${where}`;
        option.disabled = device.state !== "Booted";
        choose.append(option);
      }
      choose.value = next;
    }
    if (force || next !== watching) await show(next);
    else await capture();
  };
  const load = async () => update(await call("simulator_devices", { thread: tabs.thread }), true);
  simulatorPanels.set(panel, update);
  choose.addEventListener("change", async () => {
    if (!choose.value) return;
    const picked = (await call("simulator_devices", { thread: tabs.thread }))?.find((d) => d.udid === choose.value);
    if (picked) shape = deviceShape(picked);
    show(choose.value);
  });
  refresh.addEventListener("click", load);
  install.addEventListener("click", async () => {
    install.disabled = true;
    install.textContent = t("Installing…");
    try {
      if (await did("simulator_install_helper") && alive()) await load();
    } finally {
      install.disabled = false;
      install.textContent = t("Enable live video and input");
    }
  });
  load();
}

/// What the hardware around a simulator's screen looks like, from its device type: a Dynamic
/// Island, a notch, a home button, an iPad's even bezel, or no frame for anything else.
function deviceShape(device) {
  const name = `${device.type_id || ""} ${device.name || ""}`.replace(/[-._]/g, " ");
  if (device.platform === "android") {
    if (/\bTablet\b|\bFold/i.test(name)) return "ipad";
    return /\b(Phone|Pixel)\b/i.test(name) ? "android" : "plain";
  }
  if (/\biPad\b/i.test(name)) return "ipad";
  if (!/\biPhone\b/i.test(name)) return "plain";
  if (/\bSE\b|iPhone [678]\b/i.test(name)) return "home";
  if (/iPhone (X|XS|XR|11|12|13)\b|iPhone 14( Plus)?\b(?! Pro)|iPhone 1[67]e\b/i.test(name)) return "notch";
  return "island";
}

function deviceFrame(screenImage) {
  const device = text("div", "device");
  for (const button of ["action", "volume-up", "volume-down", "power"]) {
    const part = text("span", "device-button");
    part.dataset.button = button;
    device.append(part);
  }
  const screen = text("div", "device-screen");
  screen.append(screenImage, text("span", "device-cutout"));
  device.append(screen, text("span", "device-home"));
  return device;
}

/// Sizes the frame to the largest that fits the tab: the bezel is a fixed share of the screen's
/// width, so a small window gets a small phone rather than a cropped one.
function layoutDevice(device, view, image, shape) {
  const width = image.naturalWidth || 1179;
  const height = image.naturalHeight || 2556;
  const landscape = width > height;
  const short = Math.min(width, height);
  const bezel = shape === "plain" ? 0 : shape === "android" ? 0.03 : 0.045;
  const chin = shape === "home" ? 0.2 : 0;
  // Bezel and chin are shares of the screen's short side.
  const across = (landscape ? width : height) / short;
  const outerShort = 1 + 2 * bezel;
  const outerLong = across + 2 * bezel + 2 * chin;
  const room = { w: Math.max(0, view.clientWidth - 48), h: Math.max(0, view.clientHeight - 48) };
  const unit = landscape
    ? Math.min(room.w / outerLong, room.h / outerShort)
    : Math.min(room.w / outerShort, room.h / outerLong);
  const radius = { island: 0.14, notch: 0.11, home: 0, ipad: 0.05, plain: 0.03, android: 0.08 }[shape] ?? 0.12;
  device.dataset.shape = shape;
  device.dataset.landscape = String(landscape);
  device.style.setProperty("--unit", `${Math.max(1, unit)}px`);
  device.style.setProperty("--bezel", String(bezel));
  device.style.setProperty("--chin", String(chin));
  device.style.setProperty("--radius", String(radius));
  device.style.setProperty("--screen-w", `${(landscape ? across : 1) * unit}px`);
  device.style.setProperty("--screen-h", `${(landscape ? 1 : across) * unit}px`);
}

// Editor --------------------------------------------------------------------
// A file tab is an editor: CodeMirror (vendor/codemirror, loaded the first time one is
// opened), saving with Cmd-S through `tree_write`. What is typed and not yet saved is held
// here by conversation and path, so a redraw or a look at another conversation loses nothing.
// A save names the modification time the text was read at, and the core refuses it when the
// disk has moved on — an agent's edit is never written over without the person saying so.
let codeReady = null;
function loadCode() {
  if (window.OrochiCode) return Promise.resolve(window.OrochiCode);
  codeReady ??= new Promise((resolve, reject) => {
    const node = document.createElement("script");
    node.setAttribute("src", "vendor/codemirror/codemirror.min.js");
    node.onload = () => (window.OrochiCode ? resolve(window.OrochiCode) : reject(new Error("the editor did not load")));
    node.onerror = () => reject(new Error("the editor did not load"));
    (document.head || document.body || el("app")).append(node);
  });
  return codeReady;
}

const buffers = new Map();
const editors = new Map();
const bufferKey = (thread, path) => `${thread}:${path}`;
const unsaved = (thread, path) => buffers.has(bufferKey(thread, path));

/// Text shown and not edited, coloured once the editor's languages are there: `node` holds the
/// plain text until then, and keeps it where the language is not a known one.
function colour(node, code, name) {
  if (!name || code.length > 200_000) return;
  loadCode()
    .then((lib) => lib.highlight(code, name))
    .then((runs) => {
      if (!runs || node.textContent !== code) return;
      node.replaceChildren();
      for (const [piece, classes] of runs) {
        if (!classes) node.append(document.createTextNode(piece));
        else node.append(text("span", classes, piece));
      }
    })
    .catch(() => {});
}

/// The numbered lines of the side viewer, coloured the same way: the whole file is read as one
/// text (a string or a comment runs over lines) and dealt back out to its rows.
function colourLines(code, lines, name) {
  const whole = lines.join("\n");
  if (!name || whole.length > 200_000) return;
  loadCode()
    .then((lib) => lib.highlight(whole, name))
    .then((runs) => {
      if (!runs) return;
      const rows = code.querySelectorAll(".src");
      let at = 0;
      let fresh = [];
      const flush = () => {
        const row = rows[at];
        if (row && row.textContent === lines[at]) row.replaceChildren(...fresh);
        fresh = [];
        at += 1;
      };
      for (const [piece, classes] of runs) {
        const parts = piece.split("\n");
        parts.forEach((part, index) => {
          if (index) flush();
          if (part) fresh.push(classes ? text("span", classes, part) : document.createTextNode(part));
        });
      }
      flush();
    })
    .catch(() => {});
}

const SHELLS = new Set(["sh", "bash", "zsh", "shell", "fish", "console", "shell-session", "terminal"]);

/// What a shell block has the person type: the block itself, or, where it is a transcript
/// (`$ command` followed by what it printed), only the commands.
function asTyped(code, lang) {
  const lines = String(code).replace(/\r/g, "").split("\n");
  const prompted = lines.filter((line) => /^\s*[$%] /.test(line));
  const transcript = ["console", "shell-session", "terminal"].includes(String(lang).toLowerCase());
  if (transcript && !prompted.length) return "";
  const kept = prompted.length ? prompted.map((line) => line.replace(/^\s*[$%] /, "")) : lines;
  return kept.join("\n").trim();
}

/// Opens a terminal tab of the conversation and types the command into its shell.
function runInTerminal(command) {
  const id = openTerminalTab();
  if (id) pendingRuns.set(`${tabs.thread}:${id}`, command);
}
const pendingRuns = new Map();

/// A fenced block of a message: its language named, a button that copies it, and its colours.
function codeBlock(pre, code, lang) {
  const box = text("div", "codeblock");
  const bar = text("div", "codeblock-bar");
  bar.append(text("span", "lang", lang || ""));
  const copy = action(t("Copy"), () => {
    copyText(code);
    copy.textContent = t("Copied");
    setTimeout(() => { copy.textContent = t("Copy"); }, 1200);
  }, "copy");
  bar.append(copy);
  // A command an agent wrote is run only by the person's press, in a shell of their own in a
  // new tab, where they see it typed. Never in another computer's window: the shell is here.
  const command = SHELLS.has(String(lang || "").toLowerCase()) ? asTyped(code, lang) : "";
  if (command && !PEER) {
    const run = action("", () => runInTerminal(command), "run");
    run.append(drawn("play"), text("span", null, t("Run")));
    run.title = t("Run in a new terminal tab");
    run.setAttribute("aria-label", t("Run in a new terminal tab"));
    bar.append(run);
  }
  box.append(bar, pre);
  colour(pre.querySelectorAll("code")[0] || pre, code, lang);
  return box;
}

/// A note about a place in a file, asked for where the place is. It becomes part of the next
/// message (`drawReview`); Enter keeps it, Esc lets it go.
function askNote(anchor, where, keep) {
  for (const open of document.querySelectorAll(".note-form")) open.remove();
  const form = text("form", "note-form");
  const box = document.createElement("textarea");
  box.rows = 2;
  box.setAttribute("placeholder", `${t("Comment on")} ${where}`);
  box.setAttribute("aria-label", `${t("Comment on")} ${where}`);
  const row = text("div", "note-row");
  const cancel = action(t("Cancel"), () => form.remove());
  const add = text("button", "primary", t("Add comment"));
  add.type = "submit";
  row.append(text("span", "note-hint", t("Sent with your next message")), cancel, add);
  form.append(box, row);
  const done = () => {
    const note = box.value.trim();
    form.remove();
    if (note) keep(note);
  };
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    done();
  });
  form.addEventListener("click", (event) => event.stopPropagation());
  box.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && !event.shiftKey && !event.isComposing) {
      event.preventDefault();
      done();
    } else if (event.key === "Escape") {
      event.preventDefault();
      event.stopPropagation();
      form.remove();
    }
  });
  anchor.after(form);
  box.focus?.();
  return { form, box, done };
}

async function drawFileTab(id, panel, source, mode = null) {
  const tab = tabs.tabs[id];
  const thread = tabs.thread;
  const file = await call("tree_read", { thread, path: tab.path });
  // The tab may have been closed, or the conversation changed, while the file was read.
  if (!tabs.panels.has(id) || tabs.panels.get(id) !== panel || tabs.thread !== thread) return;
  editors.get(panel)?.destroy();
  editors.delete(panel);
  panel.replaceChildren();
  if (!file) {
    panel.append(text("p", "empty", t("This file could not be read.")));
    return;
  }
  const key = bufferKey(thread, file.path);
  // Another computer's files are read here and written there.
  const editable = !PEER && !file.binary && !file.image && !file.truncated;
  const rendered = Boolean(viewKind(file)) && !source && !buffers.has(key);
  const diffing = mode === "diff" && editable && !rendered;
  const redraw = (next = source, nextMode = mode) => drawFileTab(id, panel, next, nextMode);

  const head = text("div", "viewer-head editor-head");
  const crumbs = text("span", "crumbs");
  const parts = file.path.split("/");
  parts.forEach((part, index) => {
    if (index) crumbs.append(text("span", "sep", "/"));
    crumbs.append(text("span", index === parts.length - 1 ? "here" : "crumb", part));
  });
  head.append(crumbs, badge(file.status));
  const state_ = text("span", "editor-state");
  head.append(state_);
  const tools = text("div", "editor-tools");
  const save = text("button", "primary editor-save", t("Save"));
  save.type = "button";
  save.title = `${t("Save")} (${MOD}S)`;
  save.hidden = true;
  tools.append(save);
  if (viewKind(file)) tools.append(action(viewToggleLabel(file, !rendered), () => redraw(rendered, null)));
  if (editable && file.status && file.status !== "untracked" && !rendered) {
    const toggle = action(t(diffing ? "Edit" : "Changes"), () => redraw(source, diffing ? null : "diff"));
    toggle.setAttribute("aria-pressed", String(diffing));
    tools.append(toggle);
  }
  if (!PEER && /\.html?$/i.test(file.path)) tools.append(action(t("Preview"), () => openBrowserTab("", file.path)));
  const more = action("", () => {}, "act more");
  more.append(drawn("ellipsis"));
  more.setAttribute("aria-label", t("More"));
  more.addEventListener("click", (event) => {
    event.stopPropagation();
    openMenu(event, [
      { key: "reload", label: "Reload from disk", icon: "refresh", run: async () => {
        if (buffers.has(key) && !(await ask({ title: t("Reload from disk"), body: t("What you typed and did not save will be lost."), verb: t("Reload") }))) return;
        buffers.delete(key);
        markDirty(id, false);
        redraw();
      } },
      { key: "mention", label: "Add to message", icon: "message", run: () => { showTab("chat"); mention(file.path); } },
      { key: "copy", label: "Copy path", icon: "copy", run: () => copyText(file.path) },
      "sep",
      { local: true, key: "external", label: "Open in editor", icon: "external-link", run: () => call("open_path", { thread, path: file.path, reveal: false }) },
      { local: true, key: "reveal", label: "Reveal", icon: "folder-open", run: () => call("open_path", { thread, path: file.path, reveal: true }) },
    ]);
  });
  tools.append(more);
  head.append(tools);
  panel.append(head);

  const bar = text("div", "viewer-bar");
  bar.hidden = true;
  panel.append(bar);
  const body = text("div", "doc-file");
  panel.append(body);

  if (!editable || rendered) {
    state_.textContent = file.binary || file.image ? size(file.bytes) : `${file.lines} ${t("lines")} · ${size(file.bytes)}`;
    fileBody(body, file, { thread, line: tab.line, source, redraw });
    return;
  }

  // The text as it is on disk is drawn at once; the editor takes its place when it has loaded,
  // and a window whose editor cannot load still reads the file.
  fileBody(body, file, { thread, line: tab.line, source: true, redraw });
  const lib = await loadCode().catch(() => null);
  if (!lib || !tabs.panels.has(id) || tabs.panels.get(id) !== panel || tabs.thread !== thread) return;
  body.replaceChildren();
  body.classList.add("editing");

  if (diffing) {
    const before = await quietly("tree_original", { thread, path: file.path, staged: false });
    if (tabs.panels.get(id) !== panel) return;
    state_.textContent = t("Compared with the last commit");
    editors.set(panel, lib.diff(body, { before: before ?? "", after: buffers.get(key)?.text ?? file.text, path: file.path, split: (body.clientWidth || 900) >= 720 }));
    return;
  }

  const kept = buffers.get(key);
  let base = kept?.base ?? file.modified_at;
  const say = (dirty) => {
    state_.textContent = dirty ? t("Edited") : `${t("Saved")} · ${size(file.bytes)}`;
    state_.dataset.dirty = String(dirty);
    save.hidden = !dirty;
    markDirty(id, dirty);
  };
  const conflict = (words) => {
    bar.hidden = false;
    bar.replaceChildren(text("span", null, words));
    bar.append(action(t("Load theirs"), () => {
      buffers.delete(key);
      markDirty(id, false);
      redraw();
    }));
    bar.append(action(t("Keep mine"), () => store(true)));
  };
  const store = async (force = false) => {
    const words = editor.value;
    save.disabled = true;
    const saved = await invoke("tree_write", { thread, path: file.path, text: words, expect: force ? null : base })
      .catch((error) => ({ error: String(error) }));
    save.disabled = false;
    if (saved?.error) {
      if (/changed on disk/.test(saved.error)) conflict(t("This file changed on disk since you opened it."));
      else report(saved.error);
      return;
    }
    base = saved.modified_at;
    file.bytes = saved.bytes;
    bar.hidden = true;
    buffers.delete(key);
    editor.saved(words);
    say(false);
    if (state.tree?.thread === thread) drawFiles(true);
  };
  const editor = lib.editor(body, {
    doc: file.text,
    path: file.path,
    line: tab.line,
    wrap: isMarkdown(file.path),
    save: () => store(),
    change: (dirty) => {
      say(dirty);
      if (dirty && tab.preview) {
        // Typing in a file is keeping it.
        tab.preview = false;
        persistTabs();
        drawTabs();
      }
    },
  });
  editors.set(panel, editor);
  editor.view.dom?.addEventListener?.("input", () => {});
  // What was typed before this redraw, over what the disk has now.
  if (kept && kept.text !== file.text) {
    editor.view.dispatch({ changes: { from: 0, to: editor.view.state.doc.length, insert: kept.text } });
    if (kept.base !== file.modified_at) conflict(t("This file changed on disk while you were editing it."));
  } else {
    buffers.delete(key);
    say(false);
  }
  // Every change is kept as it is made: the panel may be taken away at any moment.
  editor.keep = () => {
    if (editor.dirty) buffers.set(key, { text: editor.value, base });
    else buffers.delete(key);
  };
  body.addEventListener("keyup", editor.keep);
  body.addEventListener("input", editor.keep);
  body.addEventListener("paste", () => setTimeout(editor.keep, 0));
  body.addEventListener("cut", () => setTimeout(editor.keep, 0));
  save.addEventListener("click", () => store());
  // A note on the line the caret is on, for the next message.
  const note = action(t("Comment"), () => {
    const view = editor.view;
    const line = view.state.doc.lineAt(view.state.selection.main.head).number;
    askNote(head, `${file.path}:${line}`, (words) => {
      state.comments.push([file.path, line, words]);
      drawReview();
      report(`${state.comments.length} ${t("comments waiting")}`);
    });
  });
  note.title = t("Comment on this line");
  tools.prepend(note);
  if (tabs.active === id) editor.focus();
}

/// A panel about to be thrown away keeps what was typed in it and lets its editor go.
function dropEditor(panel) {
  const editor = editors.get(panel);
  if (!editor) return;
  editor.keep?.();
  editor.destroy();
  editors.delete(panel);
}

/// A tab says its file has unsaved edits with a dot in place of its ×.
function markDirty(id, dirty) {
  const tab = tabs.tabs[id];
  if (!tab || Boolean(tab.dirty) === dirty) return;
  tab.dirty = dirty;
  drawTabs();
}

/// Closing a tab with unsaved edits asks first.
async function closeTabAsking(id) {
  const tab = tabs.tabs[id];
  const key = tab?.kind === "file" ? bufferKey(tabs.thread, tab.path) : null;
  const panel = tabs.panels.get(id);
  editors.get(panel)?.keep?.();
  if (key && buffers.has(key)) {
    const sure = await ask({
      title: t("Close without saving?"),
      body: `${tab.path.split("/").pop()} — ${t("What you typed and did not save will be lost.")}`,
      verb: t("Discard"),
    });
    if (!sure) return;
    buffers.delete(key);
  }
  dropEditor(panel);
  buffers.delete(key);
  closeTab(id);
}

// Quick open: a file by name, in the conversation's tree, opened as a preview tab.
const quick = { open: false, hits: [], at: 0, asked: 0, timer: null };

function closeQuickOpen() {
  quick.open = false;
  el("doc-menu").hidden = true;
}

/// The menu opens under the `+` it belongs to, as a browser's does: the one pressed, or for ⌘T
/// the one of the side the keys are on. It stays inside the window.
function placeTabMenu(menu, anchor = null) {
  const side = tabs.target?.g ?? tabs.focus ?? 0;
  const button = anchor || el(side === 0 ? "doc-tabs" : "doc-tabs-2")?.querySelectorAll?.(".doc-new")?.[0];
  const box = button?.getBoundingClientRect?.();
  if (!box || !box.width) return;
  const width = menu.offsetWidth || 260;
  const room = window.innerWidth || Infinity;
  const left = Math.max(8, Math.min(box.left, room - width - 8));
  menu.style.left = `${Math.round(left)}px`;
  menu.style.top = `${Math.round(box.bottom + 4)}px`;
}

/// What a new tab can be: the `+` button and ⌘T.
function openNewMenu(anchor = null) {
  if (!tabs.thread) return;
  quick.open = true;
  const menu = el("doc-menu");
  menu.hidden = false;
  menu.dataset.kind = "new";
  menu.replaceChildren();
  for (const [what, label, run] of [
    ["terminal", t("Terminal"), () => { closeQuickOpen(); openTerminalTab(); }],
    ["browser", t("Browser"), () => { closeQuickOpen(); openBrowserTab(); }],
    ["simulator", t("Simulator"), () => { closeQuickOpen(); openSimulatorTab(); }],
    ["file", t("File…"), () => openQuickOpen()],
  ].filter(([what]) => !PEER || what === "file")) {
    const row = text("div", "doc-item");
    row.dataset.item = what;
    row.append(drawn(what === "terminal" ? "terminal" : what === "browser" || what === "agents" ? "globe" : what === "simulator" ? "eye" : "file"), text("span", null, label));
    row.addEventListener("click", (event) => {
      event.stopPropagation();
      run();
    });
    menu.append(row);
  }
  placeTabMenu(menu, anchor);
}

function openQuickOpen() {
  if (!tabs.thread) return;
  quick.open = true;
  quick.hits = [];
  quick.at = 0;
  const menu = el("doc-menu");
  menu.hidden = false;
  menu.dataset.kind = "find";
  menu.replaceChildren();
  const input = text("input", "doc-find");
  input.type = "search";
  input.id = "doc-find";
  input.placeholder = t("Find a file…");
  input.setAttribute("aria-label", t("Find a file…"));
  input.addEventListener("input", () => {
    clearTimeout(quick.timer);
    quick.timer = setTimeout(() => quickSearch(input.value), 120);
  });
  input.addEventListener("keydown", (event) => {
    if (event.key === "ArrowDown") quick.at = Math.min(quick.hits.length - 1, quick.at + 1);
    else if (event.key === "ArrowUp") quick.at = Math.max(0, quick.at - 1);
    else if (event.key === "Enter") {
      const hit = quick.hits[quick.at];
      if (hit) chooseQuick(hit);
    } else if (event.key === "Escape") closeQuickOpen();
    else return;
    event.preventDefault();
    drawQuick();
  });
  menu.append(input, text("div", "doc-hits"));
  placeTabMenu(menu);
  input.focus?.();
}

async function quickSearch(query) {
  const asked = ++quick.asked;
  const q = query.trim();
  if (q.length < 2) {
    quick.hits = [];
  } else {
    const hits = await quietly("tree_find", { thread: tabs.thread, query: q, by: "name", limit: 50 });
    if (asked !== quick.asked) return;
    quick.hits = hits || [];
  }
  quick.at = 0;
  drawQuick();
}

function drawQuick() {
  const host = el("doc-menu").querySelectorAll(".doc-hits")[0];
  if (!host) return;
  host.replaceChildren();
  quick.hits.forEach((hit, index) => {
    const row = text("div", "doc-hit", hit.path);
    row.setAttribute("aria-selected", String(index === quick.at));
    row.dataset.path = hit.path;
    row.addEventListener("click", () => chooseQuick(hit));
    host.append(row);
  });
}

function chooseQuick(hit) {
  closeQuickOpen();
  openFileTab(hit.path, { line: hit.line ?? null, preview: true });
}

document.addEventListener("click", (event) => {
  if (quick.open && !el("doc-menu").contains?.(event.target)) closeQuickOpen();
});

// Keys follow an editor's: they are taken on the window so a terminal or a page in a tab
// cannot swallow them. Whether the native menu gets ⌘W first is not measured.
document.addEventListener("keydown", (event) => {
  if (!tabs.thread || state.office || state.settings) return;
  const mod = event.metaKey || event.ctrlKey;
  if (mod && !event.shiftKey && !event.altKey && event.key === "t") {
    event.preventDefault();
    openNewMenu();
  } else if (mod && !event.shiftKey && !event.altKey && event.key === "p") {
    event.preventDefault();
    openQuickOpen();
  } else if (mod && !event.shiftKey && !event.altKey && event.key === "w" && tabs.active !== "chat") {
    event.preventDefault();
    closeTabAsking(tabs.active);
  } else if (mod && !event.shiftKey && !event.altKey && /^[1-9]$/.test(event.key)) {
    const id = tabs.order[Number(event.key) - 1];
    if (id) {
      event.preventDefault();
      showTab(id);
    }
  } else if (mod && !event.shiftKey && !event.altKey && event.key === "\\") {
    event.preventDefault();
    toggleSplit();
  } else if (event.ctrlKey && event.key === "Tab") {
    event.preventDefault();
    const ids = tabs.groups[tabs.focus].ids;
    const step = event.shiftKey ? -1 : 1;
    showTab(ids[(ids.indexOf(tabs.active) + step + ids.length) % ids.length]);
  }
});

for (const g of [0, 1]) {
  el(`group-${g}`).addEventListener("pointerdown", () => focusGroup(g), true);
  // A tab dropped on a side's strip or body goes there.
  for (const part of [stripOf(g), bodyOf(g)]) {
    part.addEventListener("dragover", (event) => { if (draggedTab) event.preventDefault(); });
    part.addEventListener("drop", (event) => {
      if (!draggedTab) return;
      event.preventDefault();
      const id = draggedTab;
      draggedTab = null;
      moveTab(id, g);
    });
  }
}
{
  const handle = el("pane-handle");
  const setRatio = (r) => {
    tabs.ratio = clampRatio(r);
    layoutGroups();
  };
  handle.addEventListener("pointerdown", (event) => dragEdge(handle, event, (moved) => {
    const box = handle.parentNode?.getBoundingClientRect?.();
    if (box?.width) setRatio((moved.clientX - box.left) / box.width);
  }, persistTabs));
  handle.addEventListener("dblclick", () => {
    setRatio(0.5);
    persistTabs();
  });
  handle.addEventListener("keydown", (event) => {
    const step = (event.shiftKey ? 0.1 : 0.02) * ({ ArrowLeft: -1, ArrowRight: 1 }[event.key] || 0);
    if (!step) return;
    event.preventDefault();
    setRatio(tabs.ratio + step);
    persistTabs();
  });
}

// Loop ----------------------------------------------------------------------
// Office --------------------------------------------------------------------
// The window's home: every conversation's team at work in one place, as a small company. A
// project is a floor, a conversation is a room with its own team, an agent is someone at a
// desk — typing while it works, a hand up when it needs the person, an assistant beside it for
// each sub-agent its CLI runs. It reads what the sidebar and the live seats already carry, so
// it costs no query of its own.
const ROOM_ORDER = { needs_you: 0, working: 1, queued: 2, background: 3, held: 4 };

/// Which of the sidebar's pages is open, including the assistant's own conversation.
function markPages() {
  const count = state.residents.reduce((total, resident) =>
    total + (isBrain(resident.name) ? resident.unread_notifications || 0 : 0), 0);
  const brainBadge = el("assistant-btn").querySelectorAll(".brain-notification-count")[0];
  if (brainBadge) {
    brainBadge.hidden = count === 0;
    brainBadge.textContent = count > 99 ? "99+" : String(count);
    brainBadge.setAttribute("aria-label", `${t("Unread notifications")} ${count}`);
  }
  const assistant = state.residents.some((resident) => resident.thread_id === state.thread);
  const open = state.settings ? (state.mobilePage ? "mobile-btn" : "settings-btn")
    : state.panel === "issues" ? null
    : state.panel === "activity" ? "activity"
    : state.panel === "assistant" ? "assistant-btn"
    : state.office ? "office-btn"
    : assistant ? "assistant-btn" : null;
  for (const id of ["assistant-btn", "office-btn", "activity", "mobile-btn", "settings-btn"]) {
    const row = el(id);
    row.setAttribute("aria-current", id === open ? "page" : "false");
  }
}

function leaveOffice() {
  if (!state.office) return;
  state.office = false;
  el("office").hidden = true;
  el("thread").hidden = false;
  el("side").hidden = false;
  markPages();
}

function enterOffice() {
  state.office = true;
  state.settings = null;
  state.panel = ["activity", "assistant", "issues"].includes(state.panel) ? null : state.panel;
  el("activity-page").hidden = true;
  el("issues-page").hidden = true;
  el("assistant-page").hidden = true;
  el("settings").hidden = true;
  el("thread").hidden = true;
  el("side").hidden = true;
  el("office").hidden = false;
  state.officeSig = "";
  markPages();
  drawOffice();
  void watchMachines();
}

// The office of each computer (docs/desktop-remote-design.md): this one's is drawn from what the
// window already holds, another's from a reading of its own, kept apart so that a room there never
// opens or closes because the person looked somewhere else.
const machines = { known: [], shown: null, at: new Map() };
const floorOf = () => machines.at.get(machines.shown) || state;
const shownMachine = () => machines.known.find((peer) => peer.key === machines.shown) || null;
const freshMachine = () => ({
  projects: [], navigation: [], live: [], tasks: [], talk: [], flown: new Map(), mailSeen: new Set(),
  officeLast: null, officeWrap: new Map(), officeLeaving: new Map(), officeHidden: new Set(), officeNew: new Map(), officeUntil: 0,
  read: false, stale: false, busy: false, next: 0, connected: false, error: "", listed: "",
});

function knowMachines(known) {
  machines.known = PEER ? [] : known;
  for (const key of machines.at.keys()) if (!machines.known.some((peer) => peer.key === key)) machines.at.delete(key);
  for (const peer of machines.known) if (!machines.at.has(peer.key)) machines.at.set(peer.key, freshMachine());
  if (machines.shown && !machines.at.has(machines.shown)) machines.shown = null;
  state.officeSig = "";
  if (state.office) drawOffice();
  drawSidebar();
  void watchMachines();
}

/// Another computer is asked while the window can be seen, since the list at the side has its
/// conversations; its link closes by itself a minute after the last look (`peers.rs`). What moves
/// there is read at most every two seconds.
async function watchMachines() {
  if (document.hidden) return;
  const inOffice = state.office && !state.settings && !state.panel;
  await Promise.all(machines.known.map(async ({ key }) => {
    const there = machines.at.get(key);
    if (!there || there.busy) return;
    there.busy = true;
    const ask = (command, args = {}) => native("peer_call", { key, command, args });
    try {
      const moved = await native("peer_changed", { key });
      there.connected = moved.connected;
      there.error = moved.connected ? "" : moved.error || "";
      if (moved.all || moved.threads.length) there.stale = true;
      if (there.connected && (there.stale || !there.read) && Date.now() >= there.next) {
        there.next = Date.now() + 2000;
        // Before the read: what moves while it is under way is read next.
        there.stale = false;
        const [projects, residents, live, tasks, talk] = await Promise.all([
          ask("sidebar", { limit: 30, archived: false }), ask("residents"), ask("live_seats"), ask("live_tasks"),
          ask("chatter", { since: Date.now() - CHATTER_MS }),
        ]);
        Object.assign(there, {
          projects: projects || [], navigation: navigationOf(projects || [], residents || []),
          live: live || [], tasks: tasks || [], talk: talk || [], read: true,
        });
      }
    } catch (error) {
      there.stale = true;
      there.connected = false;
      there.error = String(error);
    } finally {
      there.busy = false;
    }
  }));
  let moved = false;
  for (const there of machines.at.values()) {
    const listed = JSON.stringify([there.navigation, there.live, there.tasks, there.error]);
    if (listed === there.listed) continue;
    there.listed = listed;
    moved = true;
  }
  // A name being typed is not taken away.
  if (moved && !state.renaming) drawSidebar();
  if (inOffice && machines.known.length) drawOffice();
}
if (!PEER) setInterval(watchMachines, 1000);

/// A room of this computer opens here, one of another in that computer's window.
function enterRoom(id, asking = false) {
  if (!machines.shown) return asking ? answerAt(id) : select(id);
  return call("peer_open", { key: machines.shown, thread: id });
}
const roomMenu = (id) => (machines.shown
  ? [{ key: "open", label: "Open", icon: "message", run: () => enterRoom(id) }]
  : threadMenuFor(id));

const askingIn = (projects) => projects.reduce((n, p) => n + p.threads.filter((th) => th.asking > 0).length, 0);

/// Whose office is shown: there once another computer has been added.
function drawMachines() {
  const host = el("office-machines");
  host.hidden = !machines.known.length;
  // Kept while nothing on it changed: a redraw would take the keyboard's place on it away.
  const rows = machines.known.length
    ? [{ key: null, name: t("This computer"), asking: askingIn(state.projects), off: false },
      ...machines.known.map((peer) => {
        const there = machines.at.get(peer.key);
        return { key: peer.key, name: peer.name, asking: askingIn(there.projects), off: Boolean(there.error) };
      })]
    : [];
  const sig = JSON.stringify([machines.shown, rows]);
  if (host.dataset.sig === sig) return;
  host.dataset.sig = sig;
  host.replaceChildren();
  host.setAttribute("role", "group");
  host.setAttribute("aria-label", t("Choose the computer to look at"));
  for (const { key, name, asking, off } of rows) {
    const tab = text("button", "machine");
    tab.type = "button";
    tab.dataset.machine = key || "here";
    tab.dataset.off = String(off);
    tab.setAttribute("aria-pressed", String(key === machines.shown));
    tab.append(text("span", "name", name));
    tab.title = off ? `${name} — ${t("not connected")}` : name;
    if (off) {
      tab.prepend(drawn("ban"));
      tab.setAttribute("aria-label", tab.title);
    } else if (asking) {
      const count = text("span", "asking", String(asking));
      count.title = t("Needs you");
      tab.append(count);
    }
    tab.addEventListener("click", () => {
      machines.shown = key;
      state.officeSig = "";
      drawOffice();
      el("office-machines").querySelectorAll?.(".machine")?.forEach?.((node) => {
        if (node.dataset.machine === (key || "here")) node.focus?.();
      });
    });
    host.append(tab);
  }
}

const CHATTER_MS = 5 * 60 * 1000;
/// A message is news for this long: its envelope travels once, the speaker's mouth moves, and an
/// unopened envelope waits on the one it was for.
const FRESH_MS = 8 * 1000;
const UNREAD_MS = 60 * 1000;
const FLIGHT_MS = 2600;
const WIRE_MS = 4200;
const sameRole = (a, b) => Boolean(a) && Boolean(b) && lowered(a) === lowered(b);

/// What agents said to each other lately, across every conversation (`chatter`): each message
/// knows which conversation's seat sent it and which received it, so the office can draw it
/// over one avatar and as a line to another, across rooms when the two work in different
/// conversations of one project. Never across projects: the mailbox belongs to one repository.
async function readChatter() {
  if (Date.now() - (state.chatterAt || 0) < 3000) return;
  state.chatterAt = Date.now();
  state.talk = (await call("chatter", { since: Date.now() - CHATTER_MS })) || [];
}

/// The conversation's title, for a line that leaves its room.
const titleOf = (id) => floorOf().projects.flatMap((p) => p.threads).find((th) => th.id === id)?.title || "";

/// Everyone a message is for: the seat it was sent to and whoever its text mentions, among the
/// sender's own conversation (a mention names a member of the channel it was written in).
function addressees(line) {
  const out = [];
  if (line.to_thread && line.to_role) out.push({ thread: line.to_thread, role: line.to_role });
  for (const name of line.mentions || []) {
    if (["you", "channel"].includes(lowered(name)) || !line.from_thread) continue;
    if (!out.some((o) => o.thread === line.from_thread && sameRole(o.role, name))) {
      out.push({ thread: line.from_thread, role: name });
    }
  }
  return out;
}

/// A character for an agent: a bust drawn in one ink, whose hair, glasses and headset come from
/// its name so the same agent is the same face every time, and whose expression is what it is
/// doing (typing, talking, a hand up, asleep). Monochrome on purpose: the ring and the bubble say
/// the rest, and a colour is kept for the person.
function hueOf(m) {
  const seed = [...`${m.role || ""}|${m.agent || ""}`].reduce((n, c) => (n * 31 + c.charCodeAt(0)) >>> 0, 7);
  return (seed * 137) % 360;
}

function character(m, mood) {
  const NS = "http://www.w3.org/2000/svg";
  const seed = [...`${m.role || ""}|${m.agent || ""}`].reduce((n, c) => (n * 31 + c.charCodeAt(0)) >>> 0, 7);
  const hair = seed % 5;
  const extra = (seed >> 4) % 4;
  const svg = document.createElementNS(NS, "svg");
  svg.setAttribute("viewBox", "0 0 40 40");
  svg.setAttribute("class", "char");
  svg.setAttribute("aria-hidden", "true");
  const add = (tag, attrs, klass) => {
    const node = document.createElementNS(NS, tag);
    for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, String(v));
    if (klass) node.setAttribute("class", klass);
    svg.append(node);
    return node;
  };
  // Shoulders, and a tie for the one in charge.
  add("path", { d: "M5 41 Q5 29 20 28 Q35 29 35 41 Z" }, "c-body");
  if (m.lead) add("path", { d: "M18.4 28.6 L21.6 28.6 L22.4 36 L20 38 L17.6 36 Z" }, "c-tie");
  // A raised hand, for the one asking.
  if (mood === "ask" || mood === "bye") {
    const arm = document.createElementNS(NS, "g");
    arm.setAttribute("class", mood === "bye" ? "wave" : "");
    for (const [tag, attrs, klass] of [
      ["rect", { x: 31, y: 12, width: 4, height: 17, rx: 2 }, "c-arm"],
      ["circle", { cx: 33, cy: 11, r: 3 }, "c-skin"],
    ]) {
      const node = document.createElementNS(NS, tag);
      for (const [k, v] of Object.entries(attrs)) node.setAttribute(k, String(v));
      node.setAttribute("class", klass);
      arm.append(node);
    }
    svg.append(arm);
  }
  // Behind the head: a bun or long hair.
  if (hair === 3) add("circle", { cx: 20, cy: 6.5, r: 4 }, "c-hair");
  if (hair === 4) add("path", { d: "M10.5 18 Q10 6 20 6 Q30 6 29.5 18 L29.5 25 L25 25 L25 16 L15 16 L15 25 L10.5 25 Z" }, "c-hair");
  add("circle", { cx: 20, cy: 17, r: 8.5 }, "c-skin");
  // In front of the face: short hair, a cap.
  if (hair === 1) add("path", { d: "M11.5 15.5 Q12 8 20 8 Q28 8 28.5 15.5 Q24 11.5 20 12 Q15.5 11.5 11.5 15.5 Z" }, "c-hair");
  if (hair === 2) {
    add("path", { d: "M11 14.5 Q12 7.5 20 7.5 Q28 7.5 29 14.5 Z" }, "c-hair");
    add("rect", { x: 20, y: 13, width: 12, height: 2.4, rx: 1.2 }, "c-hair");
  }
  // Eyes and mouth.
  const sleeping = mood === "idle";
  if (sleeping) {
    add("path", { d: "M14.5 17.5 Q16.5 19 18.5 17.5 M21.5 17.5 Q23.5 19 25.5 17.5", fill: "none" }, "c-line");
  } else {
    const y = mood === "work" ? 18 : 17;
    add("circle", { cx: 16.5, cy: y, r: mood === "ask" ? 1.7 : 1.3 }, "c-eye");
    add("circle", { cx: 23.5, cy: y, r: mood === "ask" ? 1.7 : 1.3 }, "c-eye");
  }
  if (mood === "talk") add("ellipse", { cx: 20, cy: 22.4, rx: 2.2, ry: 1.6 }, "c-mouth talk");
  else if (mood === "ask") add("ellipse", { cx: 20, cy: 22.6, rx: 1.6, ry: 2 }, "c-mouth");
  else add("path", { d: sleeping ? "M18.5 22.5 L21.5 22.5" : "M17.5 22 Q20 24 22.5 22", fill: "none" }, "c-line");
  // Glasses, a headset, or an antenna.
  if (extra === 0) {
    add("circle", { cx: 16.5, cy: 17.5, r: 3.1, fill: "none" }, "c-frame");
    add("circle", { cx: 23.5, cy: 17.5, r: 3.1, fill: "none" }, "c-frame");
    add("path", { d: "M19.6 17.3 L20.4 17.3", fill: "none" }, "c-frame");
  }
  if (extra === 1) {
    add("path", { d: "M11.2 18 Q11 8.5 20 8.5 Q29 8.5 28.8 18", fill: "none" }, "c-frame");
    add("rect", { x: 9.6, y: 16.5, width: 3.2, height: 5.5, rx: 1.4 }, "c-set");
    add("rect", { x: 27.2, y: 16.5, width: 3.2, height: 5.5, rx: 1.4 }, "c-set");
    add("path", { d: "M12 22 Q13 25.5 17 25.5", fill: "none" }, "c-frame");
  }
  if (extra === 2) {
    add("path", { d: "M20 8.7 L20 3.6", fill: "none" }, "c-frame");
    add("circle", { cx: 20, cy: 3, r: 1.7 }, "c-set");
  }
  // Working: a laptop in front, its lid facing the person looking.
  if (mood === "work" || mood === "talk") {
    add("rect", { x: 9, y: 31, width: 22, height: 10, rx: 2 }, "c-lid");
    add("rect", { x: 17.5, y: 34.5, width: 5, height: 3, rx: 1.2 }, "c-glow");
  }
  return svg;
}

/// Someone in a room: a round avatar whose ring says what it is doing (solid and pulsing while it
/// works, dashed while idle, raised for the person), with what it is saying beside it.
/// The person the Office draws for an agent, small, wherever the conversation names one: the
/// same face every time, with the vendor's mark as a badge. A message from a member is from
/// *someone*, not from a logo.
function person(m, portrait) {
  const avatar = text("span", "avatar sm");
  avatar.style.setProperty("--hue", String(hueOf(m)));
  const frame = text("span", "frame");
  frame.append(portrait || character(m, "idle"));
  avatar.append(frame);
  const badge = face(m.agent, m.provider, m.model);
  badge.classList?.add?.("badge");
  avatar.append(badge);
  return avatar;
}

function desk(thread, m) {
  const seat = floorOf().live.find((s) => s.thread_id === thread.id && (m.lead ? s.lead : !s.lead && s.role === m.role))
    || floorOf().live.find((s) => s.thread_id === thread.id && s.role === m.role);
  const working = m.live > 0;
  const asking = thread.status === "needs_you" && m.lead;
  const key = `${thread.id}:${deskKey(m)}`;
  const leaving = floorOf().officeLeaving.has(key);
  if (!working && !leaving && !m.lead && floorOf().officeHidden.has(key)) return null;
  const node = text("div", "desk");
  node.style.setProperty("--hue", String(hueOf(m)));
  if (leaving) node.dataset.leaving = "true";
  if (floorOf().officeNew.has(key)) node.dataset.arriving = "true";
  node.dataset.live = String(working);
  node.dataset.lead = String(Boolean(m.lead));
  node.dataset.asking = String(asking);
  node.dataset.background = String(Boolean(m.background));
  const what = (doingNow(seat) || seat?.title || "").split("\n")[0].replace(/^Task:\s*/, "");
  const lines = floorOf().talk || [];
  const finished = thread.wrap === "done";
  const talk = finished ? null : lines.find((line) => line.from_thread === thread.id && speaks(m, line.from_role));
  const heard = finished ? null : lines.find((line) => addressees(line).some((o) => o.thread === thread.id && speaks(m, o.role)) && line !== talk);
  // The envelope stays only until what it carries has been looked at: the one it was sent to read
  // it, or the person opened it by pointing at or choosing that seat. It never blinks.
  const unopened = heard && heard.read !== true && Date.now() - heard.at < UNREAD_MS && !floorOf().mailSeen.has(heard.seq);
  const said = asking ? t("Needs you") : talk ? talk.text : working ? what || t("working…") : "";
  const clip = (value, n) => (value.length > n ? `${value.slice(0, n - 1)}…` : value);
  const bubble = text("div", "bubble");
  bubble.dataset.kind = asking ? "ask" : talk ? "talk" : "work";
  if (talk && !asking) {
    const to = addressees(talk)[0];
    const away = to && to.thread !== thread.id ? titleOf(to.thread) : "";
    const heardBy = to?.role || (talk.to && talk.to !== "channel" ? talk.to : "");
    const who = heardBy ? labelIn(to?.thread === thread.id ? thread : null, heardBy) : t("everyone");
    bubble.append(text("span", "to", `→ ${who}${away ? ` · ${clip(away, 18)}` : ""}`));
  }
  // Orochi's own fixed wording is kept on one line; only what an agent said is wrapped.
  const stock = asking || (!talk && working && !what);
  if (stock) bubble.dataset.stock = "true";
  bubble.append(text("span", "words", clip(said, talk ? 90 : 64)));
  if (working && !asking && !talk && !stock) bubble.append(text("span", "dots", " …"));
  bubble.hidden = !said;
  node.append(bubble);
  // Any seat is a way into its conversation; the one asking is the way to the question itself.
  node.addEventListener("click", () => enterRoom(thread.id, asking));
  menuOn(node, () => roomMenu(thread.id));
  if (asking) {
    bubble.setAttribute("role", "button");
    bubble.setAttribute("tabindex", "0");
    bubble.setAttribute("title", t("Open the question"));
    bubble.addEventListener("keydown", (event) => {
      if (event.key === "Enter" || event.key === " ") {
        event.preventDefault?.();
        enterRoom(thread.id, true);
      }
    });
  }
  node.dataset.thread = thread.id;
  node.dataset.role = m.role || "";
  if (unopened) {
    const mail = text("span", "mail");
    mail.setAttribute("title", `${heard.from}: ${heard.text}`);
    node.append(mail);
    const open = () => {
      floorOf().mailSeen.add(heard.seq);
      mail.remove?.();
    };
    node.addEventListener("mouseenter", open);
    node.addEventListener("click", open);
  }
  const avatar = text("div", "avatar");
  const frame = text("span", "frame");
  const speaking = talk && Date.now() - talk.at < FRESH_MS;
  frame.append(character(m, leaving ? "bye" : asking ? "ask" : speaking ? "talk" : working ? "work" : "idle"));
  avatar.append(frame);
  const badge = face(m.agent, m.provider, m.model);
  badge.classList?.add?.("badge");
  avatar.append(badge);
  node.append(avatar);
  const seatName = m.lead ? "lead" : m.role || m.agent;
  const given = givenIn(thread, seatName);
  node.append(text("div", "who", given || roleLabel(seatName, m.org_role)));
  const meta = text("div", "meta");
  if (given) meta.append(text("span", "role", roleLabel(seatName, m.org_role)));
  // What the lead is doing this turn is the role its seat was given.
  if (m.lead && duty(m.role)) meta.append(text("span", "role", duty(m.role)));
  if (working && seat?.started_at) {
    const clock = text("span", "since", span(Date.now() - seat?.started_at));
    clock.dataset.at = String(seat?.started_at);
    meta.append(clock);
  }
  if (m.model) meta.append(text("span", "model", m.model));
  node.append(meta);
  const helpers = tasksOf(seat, floorOf().tasks);
  if (helpers.length) {
    const row = text("div", "interns");
    for (const item of helpers) {
      const intern = text("div", "intern");
      intern.dataset.live = "true";
      const title = (item.title || t("sub-agent")).replace(/^Task:\s*/, "");
      intern.setAttribute("title", title);
      intern.append(text("span", "dot"), text("span", "label", title));
      row.append(intern);
    }
    node.append(row);
  }
  return node;
}

/// Who the Office seats for a conversation: one lead and everyone who sat beside one. A turn's
/// lead seat is named for that turn's work (`design`, `tester`, `creator`…), so over a
/// conversation the one lead is many members; drawing each as somebody put a dozen "leads" in a
/// row and the real one at the end of it. The lead is the one leading now, else the latest.
function staff(thread) {
  const all = members(thread);
  const ledAt = (m) => m.led_at ?? (m.lead ? m.last_at : 0) ?? 0;
  const leading = (m) => m.led_live ?? (m.lead ? m.live : 0);
  const leads = all.filter((m) => m.lead);
  const lead = leads.find((m) => leading(m) > 0)
    || leads.reduce((best, m) => (best && ledAt(best) >= ledAt(m) ? best : m), null);
  const out = lead ? [{ ...lead, live: leading(lead), lead: true, manager: null, key: "lead" }] : [];
  const beside = [];
  for (const m of all) {
    if (!(m.beside ?? !m.lead)) continue;
    // Whoever left the team is not at a desk: its thread and its posts stay where they are.
    if (m.left) continue;
    beside.push({ ...m, live: Math.max(0, m.live - (m.led_live ?? (m.lead ? m.live : 0))), lead: false });
  }
  return [...out, ...byName(beside)];
}

const deskKey = (m) => m.key || lowered(m.role);
/// A line said by or to `role` is this desk's: the lead answers to its own name and to "lead".
const speaks = (m, role) => sameRole(role, m.role) || (m.lead && sameRole(role, "lead"));

/// The conversation's agents as an organization: the lead on top, each member under the lead that
/// hired it, to any depth. A helper nobody is named as hiring hangs from the lead; a manager that
/// is not (or no longer) there leaves its reports under the lead too, and a loop is cut.
function chart(thread) {
  const all = staff(thread);
  const root = all.find((m) => m.lead);
  const under = new Map();
  const roots = [];
  const taken = new Set();
  for (const m of all) {
    let boss = m.manager && all.find((o) => o !== m && !o.lead && sameRole(o.role, m.manager));
    if (!boss && m !== root && root) boss = root;
    if (boss) {
      if (!under.has(boss)) under.set(boss, []);
      under.get(boss).push(m);
    } else roots.push(m);
  }
  const build = (m, path) => {
    taken.add(m);
    const kids = (under.get(m) || []).filter((k) => !path.has(k)).flatMap((k) => build(k, new Set([...path, k])));
    const seat = desk(thread, m);
    if (!seat) return kids;
    const branch = text("div", "branch");
    branch.append(seat);
    if (kids.length) {
      const row = text("div", "kids");
      row.append(...kids);
      branch.append(row);
    }
    return [branch];
  };
  const out = roots.flatMap((m) => build(m, new Set([m])));
  // Whatever a cycle left out is still somebody in the room.
  for (const m of all) if (!taken.has(m)) out.push(...build(m, new Set([m])));
  return out;
}

function room(thread, wrap = null) {
  const node = text("section", "room");
  node.dataset.status = wrap === "done" ? "done" : thread.status;
  if (wrap === "closing") node.dataset.closing = "true";
  if (floorOf().officeNew.has(thread.id)) node.dataset.arriving = "true";
  const head = document.createElement("button");
  head.type = "button";
  head.className = "room-head";
  head.append(drawn(wrap === "done" ? "check" : MARKS[thread.status] || "circle", "state"));
  head.append(text("span", "name", thread.title || t("New conversation")));
  if (wrap === "done") head.append(text("span", "finished", t("done")));
  head.append(text("span", "since", since(thread.running_since || thread.updated_at)));
  head.addEventListener("click", () => enterRoom(thread.id));
  menuOn(head, () => roomMenu(thread.id));
  node.append(head);
  const floor = text("div", "floor");
  const tree = text("div", "tree");
  for (const branch of chart(thread)) tree.append(branch);
  if (tree.children?.length) floor.append(tree);
  if (!floor.children?.length) floor.append(text("p", "empty", t("Nobody is here yet.")));
  node.append(floor);
  return node;
}


/// Each room takes as many columns as its chart needs, in the order the rooms come, and no more
/// is done to fit them together: a gap beside a wide room is left alone. Where even the whole row
/// is too narrow the chart is shrunk (`fitTrees`).
const PACK_GAP = 22;
function packRooms(host) {
  for (const grid of host.querySelectorAll(".rooms.plan")) {
    if (typeof getComputedStyle !== "function") break;
    const tracks = getComputedStyle(grid).gridTemplateColumns?.split(" ").map(parseFloat).filter((n) => n > 0) || [];
    const rooms = [...(grid.children || [])].filter((c) => c.classList?.contains("room"));
    for (const room of rooms) {
      room.style.gridColumn = "";
      const tree = room.querySelector?.(".tree");
      if (tree) {
        tree.style.transform = "";
        tree.style.margin = "";
      }
    }
    if (!tracks.length) continue;
    for (const room of rooms) {
      const tree = room.querySelector(".tree");
      if (!tree || !(tree.offsetWidth > 0)) continue;
      const need = tree.offsetWidth + 24 + 4;
      const span = Math.max(1, Math.min(tracks.length, Math.ceil((need + PACK_GAP) / (tracks[0] + PACK_GAP))));
      if (span > 1) room.style.gridColumn = `span ${span}`;
    }
    fitTrees(grid);
  }
}

/// Each chart is drawn at its natural size and shrunk, never past a legible 45%, when it is wider
/// than its room; a transform leaves the layout box alone, so the room's height is taken back by
/// hand. Beyond that it scrolls.
function fitTrees(host) {
  for (const floor of host.querySelectorAll(".floor")) {
    const tree = [...(floor.children || [])].find((c) => c.classList?.contains("tree"));
    if (!tree || typeof tree.offsetWidth !== "number") continue;
    tree.style.transform = "";
    tree.style.margin = "";
    const style = getComputedStyle(floor);
    const room = floor.clientWidth - parseFloat(style.paddingLeft || "0") - parseFloat(style.paddingRight || "0");
    const wide = tree.offsetWidth;
    if (!(room > 0) || !(wide > 0)) continue;
    const scale = Math.max(0.45, Math.min(1, room / wide));
    if (scale >= 1) continue;
    tree.style.transformOrigin = "top left";
    tree.style.transform = `scale(${scale})`;
    tree.style.margin = `0 0 ${-(tree.offsetHeight * (1 - scale))}px ${Math.max(0, (room - wide * scale) / 2)}px`;
  }
}

/// The lines: one per recent message, from the avatar that said it to each avatar it is for,
/// with a small envelope travelling along it. Drawn over the whole office, so a line may leave
/// one room and arrive in another. Placed from where the avatars are, so it is drawn after the
/// layout and again when the window changes size.
function drawWires() {
  const host = el("office-body");
  host.querySelectorAll?.(".wires")?.forEach?.((old) => old.remove?.());
  if (typeof host.getBoundingClientRect !== "function" || !state.office) return;
  packRooms(host);
  const base = host.getBoundingClientRect();
  const desks = [...host.querySelectorAll(".desk")].filter((d) => d.dataset.thread);
  const centre = (d) => {
    const box = (d.querySelector(".avatar") || d).getBoundingClientRect();
    return [box.left - base.left + host.scrollLeft + box.width / 2, box.top - base.top + host.scrollTop + box.height / 2];
  };
  const find = (thread, role) => desks.find((d) => d.dataset.thread === thread && sameRole(d.dataset.role, role))
    || (sameRole(role, "lead") && desks.find((d) => d.dataset.thread === thread && d.dataset.lead === "true"));
  const NS = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(NS, "svg");
  svg.setAttribute("class", "wires");
  svg.setAttribute("width", String(host.scrollWidth));
  svg.setAttribute("height", String(host.scrollHeight));
  svg.setAttribute("aria-hidden", "true");
  let drawn_ = 0;
  const now = Date.now();
  let pending = 0;
  for (const line of (floorOf().talk || []).slice(0, 8)) {
    // A line is drawn once, when the message is first seen, and goes when its envelope has
    // arrived. A message already old on the first look is never sent again.
    if (!floorOf().flown.has(line.seq)) floorOf().flown.set(line.seq, now - line.at > FRESH_MS ? 0 : now);
    const since = now - floorOf().flown.get(line.seq);
    if (since > WIRE_MS) continue;
    pending = Math.max(pending, WIRE_MS - since);
    const from = find(line.from_thread, line.from_role);
    if (!from) continue;
    for (const to of addressees(line)) {
      const end = find(to.thread, to.role);
      if (!end || end === from) continue;
      // A letter in flight needs somebody awake at one end; after everyone stopped it looped for the
      // whole chatter window (five minutes), as if a message were still on its way.
      if (from.dataset.live !== "true" && end.dataset.live !== "true") continue;
      const [x1, y1] = centre(from);
      const [x2, y2] = centre(end);
      const lift = Math.min(70, 24 + Math.hypot(x2 - x1, y2 - y1) / 5);
      const d = `M${x1},${y1} Q${(x1 + x2) / 2},${Math.min(y1, y2) - lift} ${x2},${y2}`;
      const path = document.createElementNS(NS, "path");
      path.setAttribute("d", d);
      path.setAttribute("class", to.thread === line.from_thread ? "wire" : "wire across");
      path.setAttribute("id", `wire-${line.seq}-${drawn_}`);
      svg.append(path);
      if (since < FLIGHT_MS) {
        const mail = document.createElementNS(NS, "g");
        mail.setAttribute("class", "letter");
        const box = document.createElementNS(NS, "rect");
        for (const [k, v] of Object.entries({ x: -6, y: -4, width: 12, height: 8, rx: 1.5 })) box.setAttribute(k, String(v));
        const flap = document.createElementNS(NS, "path");
        flap.setAttribute("d", "M-6,-4 L0,1 L6,-4");
        const move = document.createElementNS(NS, "animateMotion");
        move.setAttribute("dur", `${FLIGHT_MS / 1000}s`);
        move.setAttribute("repeatCount", "1");
        // A redraw in mid-flight carries on from where the envelope is, rather than starting over.
        move.setAttribute("begin", `${-since / 1000}s`);
        move.setAttribute("fill", "freeze");
        const route = document.createElementNS(NS, "mpath");
        route.setAttribute("href", `#wire-${line.seq}-${drawn_}`);
        move.append(route);
        // Once it has arrived the envelope is gone, not left lying on the recipient.
        const gone = document.createElementNS(NS, "set");
        gone.setAttribute("attributeName", "visibility");
        gone.setAttribute("to", "hidden");
        gone.setAttribute("begin", `${(FLIGHT_MS - since) / 1000}s`);
        mail.append(box, flap, move, gone);
        svg.append(mail);
      }
      drawn_ += 1;
    }
  }
  // The lines go when their envelopes have arrived; draw once more to take them away.
  clearTimeout(state.wireTimer);
  if (pending > 0) state.wireTimer = setTimeout(() => drawWires(), pending + 50);
  host.append(svg);
}

const WRAP_UP_MS = 60 * 1000;
const LEAVE_MS = 2400;
const ARRIVE_MS = 900;
const CLOSE_MS = 1300;

/// What changed since the last look, as a place would show it: a room opening, an agent who
/// finished waving and leaving, a conversation that ended staying a minute as done, one that was
/// deleted closing. The first look has nothing to compare and draws everything at rest.
function stepOffice(all, active) {
  const now = Date.now();
  // Nothing has been read yet: what arrives first is the office as it already is, at rest.
  if (!floorOf().officeLast && !all.length) return;
  const cur = new Map(active.map((th) => [th.id, {
    thread: th,
    live: new Set(staff(th).filter((m) => m.live > 0).map(deskKey)),
    roles: new Set(staff(th).map(deskKey)),
    lead: new Set(staff(th).filter((m) => m.lead).map(deskKey)),
  }]));
  const last = floorOf().officeLast;
  if (last) {
    for (const [id, was] of last.rooms) {
      const is = cur.get(id);
      if (is) {
        for (const role of was.live) {
          if (!is.live.has(role) && !was.lead.has(role)) floorOf().officeLeaving.set(`${id}:${role}`, now + LEAVE_MS);
        }
        for (const role of is.live) {
          floorOf().officeLeaving.delete(`${id}:${role}`);
          floorOf().officeHidden.delete(`${id}:${role}`);
        }
        for (const role of is.roles) if (!was.roles.has(role)) floorOf().officeNew.set(`${id}:${role}`, now + ARRIVE_MS);
      } else if (!floorOf().officeWrap.has(id)) {
        const still = all.find((th) => th.id === id);
        floorOf().officeWrap.set(id, still
          ? { thread: was.thread, kind: "done", until: now + WRAP_UP_MS }
          : { thread: was.thread, kind: "closing", until: now + CLOSE_MS });
      }
    }
    for (const id of cur.keys()) {
      if (!last.rooms.has(id)) floorOf().officeNew.set(id, now + ARRIVE_MS);
      floorOf().officeWrap.delete(id);
    }
  }
  floorOf().officeLast = { rooms: cur };
  for (const [id, wrap] of floorOf().officeWrap) {
    // A room wrapping up that is deleted meanwhile closes at once.
    if (wrap.kind === "done" && !all.some((th) => th.id === id)) {
      floorOf().officeWrap.set(id, { ...wrap, kind: "closing", until: Math.min(wrap.until, now + CLOSE_MS) });
    } else if (wrap.until <= now) floorOf().officeWrap.delete(id);
  }
  for (const [key, until] of floorOf().officeLeaving) {
    if (until <= now) {
      floorOf().officeLeaving.delete(key);
      floorOf().officeHidden.add(key);
    }
  }
  for (const [key, until] of floorOf().officeNew) if (until <= now) floorOf().officeNew.delete(key);
  const untils = [...floorOf().officeWrap.values()].map((w) => w.until).concat([...floorOf().officeLeaving.values(), ...floorOf().officeNew.values()]);
  floorOf().officeUntil = untils.length ? Math.min(...untils) : 0;
}

function drawOffice() {
  drawMachines();
  const machine = shownMachine();
  const there = machine && floorOf();
  const all = floorOf().projects.flatMap((p) => p.threads.map((th) => ({ ...th, where: p.name })));
  const busy = (th) => th.status in ROOM_ORDER || members(th).some((m) => m.live > 0);
  const active = all.filter(busy);
  stepOffice(all, active);
  const wrapped = [...floorOf().officeWrap].map(([id, w]) => ({ ...(all.find((th) => th.id === id) || w.thread), where: all.find((th) => th.id === id)?.where || w.thread.where, wrap: w.kind }));
  const tasks = floorOf().tasks || [];
  const sig = JSON.stringify([
    machines.shown, there && [there.read, there.connected, there.error],
    [...floorOf().officeWrap].map(([id, w]) => [id, w.kind]),
    [...floorOf().officeLeaving.keys()],
    [...floorOf().officeHidden],
    [...floorOf().officeNew.keys()],
    all.map((th) => [th.id, th.title, th.status, th.asking, th.where, th.names, members(th).map((m) => [m.role, m.agent, m.model, m.live, m.lead])]),
    floorOf().live.map((s) => [s.seat_id, s.doing, s.title]),
    tasks.map((x) => [x.item_id, x.title, x.calls]),
    (floorOf().talk || []).map((l) => l.seq),
    state.icons ? Object.keys(state.icons) : null,
  ]);
  if (sig === state.officeSig) return;
  state.officeSig = sig;

  // Only what can be drawn is counted: a message whose sender has left the office has no one to say it.
  const seated = new Set();
  for (const th of [...active, ...wrapped]) {
    for (const m of staff(th)) {
      const key = `${th.id}:${deskKey(m)}`;
      if (m.live > 0 || m.lead || !floorOf().officeHidden.has(key)) {
        seated.add(`${th.id}:${lowered(m.role)}`);
        if (m.lead) seated.add(`${th.id}:lead`);
      }
    }
  }
  const stats = el("office-stats");
  stats.replaceChildren();
  // What was never read is not a count of nothing.
  stats.hidden = Boolean(there && !there.read);
  el("office-open").hidden = !machine || Boolean(there.error);
  const asking = all.reduce((n, th) => n + (th.asking > 0 ? 1 : 0), 0);
  for (const [n, label, key] of [
    [floorOf().live.length, "at work", "work"],
    [tasks.length, "assistants", "tasks"],
    [asking, "need you", "ask"],
    [(floorOf().talk || []).filter((line) => seated.has(`${line.from_thread}:${lowered(line.from_role)}`)).length, "messages", "talk"],
    [active.length, "rooms open", "rooms"],
  ]) {
    const chip = text("span", "stat");
    chip.dataset.stat = key;
    chip.append(text("b", null, String(n)), text("span", null, t(label)));
    stats.append(chip);
  }

  const host = el("office-body");
  host.replaceChildren();
  host.dataset.away = String(Boolean(there?.error));
  const words = !there ? "" : there.error ? peerSaid(there.error) : there.read ? "" : t("Connecting…");
  if (words) {
    const said = text("p", "note", words);
    said.setAttribute("role", "status");
    host.append(said);
  }
  // Nothing read yet is not a quiet office.
  if (there && !there.read) return;
  if (!active.length && !wrapped.length) {
    const empty = text("div", "office-empty");
    const row = text("div", "floor");
    for (const provider of ["anthropic", "openai", "google"]) {
      const idle = text("div", "desk");
      idle.dataset.live = "false";
      idle.dataset.lead = "false";
      const avatar = text("div", "avatar");
      const frame = text("span", "frame");
      frame.append(character({ role: provider, agent: provider }, "idle"));
      avatar.append(frame);
      idle.append(avatar);
      row.append(idle);
    }
    empty.append(row, text("p", "empty", machine
      ? t("Nobody is at work on {name}.").replace("{name}", machine.name)
      : t("The office is quiet. Start a thread to put someone to work.")));
    host.append(empty);
  }
  const floors = new Map();
  for (const th of [...active, ...wrapped]) {
    if (!floors.has(th.where)) floors.set(th.where, []);
    floors.get(th.where).push(th);
  }
  const rank = (rows) => Math.min(...rows.map((th) => (th.wrap ? 6 : ROOM_ORDER[th.status] ?? 5)));
  for (const [where, rows] of [...floors].sort((a, b) => rank(a[1]) - rank(b[1]))) {
    rows.sort((a, b) => (a.wrap ? 6 : ROOM_ORDER[a.status] ?? 5) - (b.wrap ? 6 : ROOM_ORDER[b.status] ?? 5));
    const level = text("section", "level");
    level.append(text("h3", null, where));
    const rooms = text("div", "rooms plan");
    for (const th of rows) rooms.append(room(th, th.wrap || null));
    level.append(rooms);
    host.append(level);
  }
  // After the layout has settled, so the avatars are where the lines are drawn to.
  (window.requestAnimationFrame || ((f) => setTimeout(f, 0)))(drawWires);
}

// Seconds pass without a change in the data, so only the clocks are touched.
setInterval(() => {
  for (const node of document.querySelectorAll?.("#timeline .live-turn .clock, #spawn-steps .running .clock") || []) liveClock(node);
  if (!state.office) return;
  // A leaving agent or a room wrapping up has a time of its own; the office is drawn again then.
  if (floorOf().officeUntil && Date.now() >= floorOf().officeUntil) {
    state.officeSig = "";
    drawOffice();
  }
  for (const node of document.querySelectorAll?.("#office-body .since[data-at]") || []) {
    node.textContent = span(Date.now() - Number(node.dataset.at));
  }
}, 1000);

el("office-btn").addEventListener("click", enterOffice);
el("office-open").textContent = t("Open its window");
el("office-open").addEventListener("click", () => call("peer_open", { key: machines.shown }));

/// Opens the conversation that is asking and brings its question into view.
async function answerAt(id) {
  await select(id);
  el("timeline").querySelectorAll?.(".ask")?.[0]?.scrollIntoView?.({ block: "center" });
}

/// A project's own checkout, looked at without a conversation: the window's tabs and panes, with a
/// shell in the folder where the chat would be. It is named `ws:<project>`, as a thread is named by
/// its id, and whatever needs a folder is given the project's root (`View::cwd`).
const workspaceId = (ws) => `ws:${ws.project}`;

async function openWorkspace(project) {
  // A checkout with no conversation is a shell first of all, which another computer does not give.
  if (PEER) {
    const first = project.threads?.[0];
    return first ? select(first.id) : report(t("No conversations in this project yet"));
  }
  closeIssues();
  leaveOffice();
  closeSettings();
  closeMember();
  state.members = [];
  state.workspace = { project: project.id, root: project.root, name: project.name };
  state.thread = null;
  // What a checkout's changes are is what is in its tree, not what a turn said.
  state.scope = "unstaged";
  await refresh(true);
}

/// The panes that mean something with no conversation: the changes and the files. Team, work and
/// the plan are a conversation's.
function paneMode(workspace) {
  for (const tab of document.querySelectorAll(".tab")) {
    // The git of a checkout is read with no conversation to ask about; a conversation has its own.
    tab.hidden = workspace ? !["changes", "files", "git", "artifact"].includes(tab.dataset.pane) : tab.dataset.pane === "git";
  }
  const shown = [...document.querySelectorAll(".tab")].find((tab) => tab.getAttribute("aria-selected") === "true");
  if (workspace && shown?.hidden) showPane("changes");
}

async function drawWorkspace() {
  const ws = state.workspace;
  const project = state.projects.find((p) => p.id === ws.project);
  if (!project) {
    state.workspace = null;
    return;
  }
  ws.root = project.root;
  ws.name = project.name;
  // The checkout's own branch, from a conversation that has worked in it, else from the folder.
  const branch = project.threads.find((th) => !th.worktree && th.cwd === project.root)?.branch || project.branch;
  paneMode(true);
  syncArtifacts();
  const id = workspaceId(ws);
  const view = { thread: { id, project: project.name, branch, cwd: project.root, status: "idle", title: "", worktree: null }, seats: [], items: [], files: [] };
  el("thread-where").textContent = `${project.name} · ${branch || "—"}`;
  void drawPlace(project.root);
  el("thread-title").textContent = t("Primary checkout");
  el("thread-status").textContent = "";
  el("threads-ctl").hidden = true;
  el("interrupt").hidden = true;
  el("level-picker").hidden = true;
  state.cwd = project.root;
  state.where = `${project.name} · ${branch || "—"}`;
  state.view = view;
  state.said = [];
  state.members = [];
  if (state.tree.thread !== id) state.tree = freshTree(id);
  syncTabs(id);
  drawChanges(view);
  if (el("pane-git") && !el("pane-git").hidden) drawGit();
  if (filesShown() && !state.tree.dirs.has("")) await drawFiles(true);
}

// Issues ---------------------------------------------------------------------
// A project's GitHub issues in the conversation's place, like Activity: the list on the left,
// the one chosen with what was said under it on the right, and a conversation started from it.
// They are the issues of the repository the project's remote names and nothing wider. GitHub is
// asked when the page is looked at (`orochi issues` is the same reading); nothing is kept.
const ISSUE_STATES = [["open", "Open issues"], ["closed", "Closed issues"], ["all", "All issues"]];
const ISSUES_EMPTY = { open: "No open issues.", closed: "No closed issues.", all: "No issues." };

async function openIssues(project) {
  closeActivity();
  closeAssistant();
  closeSettings();
  state.panel = "issues";
  if (state.issues?.project !== project.id) {
    // `replies`: what was typed under each issue and not sent, kept while the page is redrawn.
    state.issues = { project: project.id, number: null, issue: null, issueError: null, which: "open", replies: new Map() };
  }
  Object.assign(state.issues, { root: project.root, name: project.name, github: project.github });
  el("thread").hidden = true;
  el("side").hidden = true;
  el("office").hidden = true;
  el("issues-page").hidden = false;
  markPages();
  await loadIssues();
}

function closeIssues() {
  if (state.panel !== "issues") return;
  state.panel = null;
  el("issues-page").hidden = true;
  // Leaving returns to where it was opened from: the office, or the conversation.
  el("office").hidden = !state.office;
  el("thread").hidden = state.office;
  el("side").hidden = state.office;
  markPages();
}

document.addEventListener("keydown", (event) => {
  if (event.key === "Escape" && state.panel === "issues" && !el("panel").open && !el("confirm").open && !el("spawn").open) {
    closeIssues();
  }
});

// What GitHub said is drawn where it was asked, including why it could not be read (nobody
// signed in to `gh`, no such repository): the notice at the foot is for the window's own errors.
async function loadIssues() {
  const view = state.issues;
  view.loading = true;
  view.error = null;
  drawIssues();
  try {
    view.listing = await invoke("issues", { root: view.root, state: view.which });
  } catch (error) {
    view.listing = null;
    view.error = issueTrouble(error);
  }
  view.loading = false;
  if (state.issues === view) drawIssues();
}

/// A failure as the core tells it: `{ kind, message }`, where `no_gh` and `signed_out` are the
/// two the page can offer a way out of.
const issueTrouble = (error) =>
  error && typeof error === "object" && error.message
    ? { kind: error.kind || "other", message: String(error.message) }
    : { kind: "other", message: String(error) };

/// Why GitHub could not be read, and where there is one, the button that fixes it: the GitHub
/// CLI put in, or its sign-in opened in a terminal (it takes a browser, like every agent's).
function issueProblem(view) {
  const host = text("div", "issues-problem");
  const { kind, message } = view.error;
  if (kind === "no_gh") {
    host.append(text("p", "empty", t("Orochi reads GitHub through the GitHub CLI (gh). It is put in Orochi's own folder; nothing else on this machine changes.")));
    const install = text("button", "primary", t(view.installing ? "Installing the GitHub CLI…" : "Install the GitHub CLI"));
    install.type = "button";
    install.dataset.action = "install-gh";
    install.disabled = Boolean(view.installing);
    install.addEventListener("click", async () => {
      view.installing = true;
      view.installError = null;
      drawIssues();
      try {
        await invoke("github_install", {});
      } catch (error) {
        view.installError = String(error);
      }
      view.installing = false;
      if (state.issues !== view) return;
      // Put in: the same reading again, which now finds it (and may ask for the sign-in next).
      if (view.installError) drawIssues();
      else await loadIssues();
    });
    host.append(install);
    if (view.installError) host.append(text("p", "empty issues-error", view.installError));
    return host;
  }
  host.append(text("p", "empty issues-error", message));
  if (kind === "signed_out") {
    const login = text("button", "primary", t("Sign in to GitHub…"));
    login.type = "button";
    login.dataset.action = "login-gh";
    login.addEventListener("click", () => {
      view.signingIn = true;
      call("github_login", { root: view.root });
    });
    host.append(login, text("p", "empty", t("It opens Terminal on `gh auth login`. The page reads GitHub again when you come back.")));
  }
  return host;
}

// The sign-in happens in another window. Coming back to this one is the moment to look again.
if (typeof window !== "undefined" && window.addEventListener) {
  window.addEventListener("focus", () => {
    const view = state.issues;
    if (state.panel !== "issues" || !view?.signingIn || view.loading) return;
    view.signingIn = false;
    loadIssues();
  });
}

async function showIssue(number) {
  const view = state.issues;
  Object.assign(view, { number, issue: null, issueError: null, commentError: null });
  drawIssues();
  try {
    const issue = await invoke("issue", { root: view.root, number });
    if (state.issues !== view || view.number !== number) return;
    view.issue = issue;
  } catch (error) {
    if (state.issues !== view || view.number !== number) return;
    view.issueError = issueTrouble(error).message;
  }
  drawIssues();
}

/// When GitHub says something happened, the way a list says it.
const issueAge = (stamp) => since(Date.parse(stamp) || 0);

function issueLabels(labels) {
  const host = text("span", "issue-labels");
  for (const label of labels || []) {
    const chip = text("span", "issue-label", label.name);
    if (label.color) chip.style.setProperty("--label", `#${label.color}`);
    host.append(chip);
  }
  return host;
}

function drawIssues() {
  const view = state.issues;
  const page = el("issues-page");
  if (!view || !page) return;
  const head = text("header", "issues-head");
  head.append(drawn("circle-dot", "icon"), text("h2", null, t("Issues")));
  const repo = text("button", "link issues-repo", view.listing?.repository || view.github || view.name);
  repo.type = "button";
  repo.setAttribute("title", t("Open on GitHub"));
  repo.addEventListener("click", () => call("open_issue", { root: view.root, number: null }));
  head.append(repo);
  const states = text("div", "issues-states");
  states.setAttribute("role", "tablist");
  for (const [which, label] of ISSUE_STATES) {
    const tab = text("button", "scope", t(label));
    tab.type = "button";
    tab.dataset.state = which;
    tab.setAttribute("role", "tab");
    tab.setAttribute("aria-selected", String(view.which === which));
    tab.addEventListener("click", () => {
      if (view.which === which) return;
      Object.assign(view, { which, number: null, issue: null, issueError: null });
      loadIssues();
    });
    states.append(tab);
  }
  head.append(states);
  const again = text("button", "issues-refresh");
  again.type = "button";
  again.setAttribute("title", t("Read GitHub again"));
  again.setAttribute("aria-label", t("Read GitHub again"));
  again.append(drawn("refresh", "icon"));
  again.addEventListener("click", () => {
    loadIssues();
    if (view.number !== null) showIssue(view.number);
  });
  const close = text("button", "issues-close", "×");
  close.type = "button";
  close.setAttribute("aria-label", t("Close"));
  close.addEventListener("click", closeIssues);
  head.append(again, close);

  const list = text("div", "issues-list");
  if (view.error) {
    list.append(issueProblem(view));
  } else if (!view.listing) {
    list.append(text("p", "empty", t(view.loading ? "Reading GitHub…" : "The issues could not be read.")));
  } else if (!view.listing.issues.length) {
    list.append(text("p", "empty", t(ISSUES_EMPTY[view.which])));
  } else {
    for (const issue of view.listing.issues) {
      const row = text("button", "issue-row");
      row.type = "button";
      row.dataset.number = String(issue.number);
      row.dataset.state = issue.state;
      row.setAttribute("aria-current", String(view.number === issue.number));
      const title = text("span", "issue-title");
      title.append(drawn(issue.state === "closed" ? "check" : "circle-dot", "icon"), text("span", "name", issue.title));
      const meta = text("span", "issue-meta");
      meta.append(text("span", null, `#${issue.number} · ${issue.author} · ${issueAge(issue.updated_at)}`));
      if (issue.comments > 0) {
        const count = text("span", "issue-comments");
        count.append(drawn("message", "icon"), text("span", null, String(issue.comments)));
        meta.append(count);
      }
      row.append(title, meta);
      if (issue.labels?.length) row.append(issueLabels(issue.labels));
      row.addEventListener("click", () => showIssue(issue.number));
      menuOn(row, () => [
        { key: "read", label: "Open", icon: "circle-dot", run: () => showIssue(issue.number) },
        { key: "web", label: "Open on GitHub", icon: "globe", run: () => call("open_issue", { root: view.root, number: issue.number }) },
        "sep",
        ...(issue.url ? [{ key: "copy-link", label: "Copy link", icon: "link", run: () => copyText(issue.url) }] : []),
        { key: "copy-number", label: "Copy issue number", icon: "copy", run: () => copyText(`#${issue.number}`) },
      ]);
      list.append(row);
    }
    if (view.listing.issues.length >= 100) {
      list.append(text("p", "empty", t("The newest {n} are shown; the rest are on GitHub.").replace("{n}", view.listing.issues.length)));
    }
  }

  const detail = text("div", "issue-detail");
  if (view.number === null) {
    detail.append(text("p", "empty", t("Choose an issue to read it.")));
  } else if (view.issueError) {
    detail.append(text("p", "empty issues-error", view.issueError));
  } else if (!view.issue) {
    detail.append(text("p", "empty", t("Reading GitHub…")));
  } else {
    const issue = view.issue;
    const top = text("div", "issue-top");
    const name = text("h3", null, issue.title);
    name.append(text("span", "issue-number", ` #${issue.number}`));
    const facts = text("div", "issue-facts");
    const badge = text("span", "issue-state", t(issue.state === "closed" ? "Closed issue" : "Open issue"));
    badge.dataset.state = issue.state;
    facts.append(badge, issueLabels(issue.labels));
    if (issue.assignees?.length) facts.append(text("span", "issue-meta", issue.assignees.map((a) => `@${a}`).join(" ")));
    const actions = text("div", "issue-actions");
    const start = (label, worktree, className) => {
      const button = text("button", className, t(label));
      button.type = "button";
      button.dataset.action = worktree ? "start-worktree" : "start";
      button.disabled = Boolean(view.starting);
      button.addEventListener("click", () => startFromIssue(worktree));
      return button;
    };
    const web = text("button", null, t("Open on GitHub"));
    web.type = "button";
    web.dataset.action = "web";
    web.addEventListener("click", () => call("open_issue", { root: view.root, number: issue.number }));
    actions.append(start("Start a thread", false, "primary"), start("Start in a worktree", true, null), web);
    top.append(name, facts, actions);
    detail.append(top);
    const said = (who, verb, stamp, body) => {
      const node = text("article", "issue-said");
      const by = text("div", "issue-by");
      by.append(text("b", null, who), text("span", null, ` ${t(verb)} · ${issueAge(stamp)}`));
      node.append(by, body.trim() ? markdown(body) : text("p", "empty", t("No description.")));
      return node;
    };
    detail.append(said(issue.author, "opened this", issue.created_at, issue.body || ""));
    for (const comment of issue.thread || []) {
      detail.append(said(comment.author, "commented", comment.created_at, comment.body || ""));
    }
    const more = issue.comments - (issue.thread || []).length;
    if (more > 0) detail.append(text("p", "empty", t("{n} more comments are on GitHub.").replace("{n}", more)));
    detail.append(issueReply(view, issue));
  }
  const body = text("div", "issues-body");
  body.append(list, detail);
  page.replaceChildren(head, body);
}

/// The box under an issue: the person's own comment, posted to GitHub as the account `gh` is
/// signed in to. It is public the moment it is sent, so the button says where it goes, and it
/// is only ever what was typed here — no agent's text is put in it.
function issueReply(view, issue) {
  const form = text("form", "issue-reply");
  const box = document.createElement("textarea");
  box.className = "issue-reply-box";
  box.setAttribute("rows", "3");
  box.setAttribute("placeholder", t("Leave a comment…"));
  box.setAttribute("aria-label", t("Leave a comment…"));
  box.value = view.replies.get(issue.number) || "";
  box.disabled = Boolean(view.commenting);
  const send = text("button", "primary", t(view.commenting ? "Commenting…" : "Comment on GitHub"));
  send.type = "submit";
  send.dataset.action = "comment";
  send.disabled = Boolean(view.commenting) || !box.value.trim();
  box.addEventListener("input", () => {
    view.replies.set(issue.number, box.value);
    send.disabled = Boolean(view.commenting) || !box.value.trim();
  });
  box.addEventListener("keydown", (event) => {
    if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
      event.preventDefault?.();
      form.requestSubmit?.();
    }
  });
  form.addEventListener("submit", async (event) => {
    event.preventDefault?.();
    const body = (view.replies.get(issue.number) || "").trim();
    if (!body || view.commenting) return;
    view.commenting = true;
    view.commentError = null;
    drawIssues();
    try {
      const made = await invoke("issue_comment", { root: view.root, number: issue.number, body });
      // What GitHub made of it goes under the issue; the typed text is gone only now that it is there.
      view.replies.delete(issue.number);
      if (made) issue.thread = [...(issue.thread || []), made];
      issue.comments += 1;
      const row = view.listing?.issues.find((r) => r.number === issue.number);
      if (row) row.comments += 1;
    } catch (error) {
      view.commentError = issueTrouble(error).message;
    }
    view.commenting = false;
    if (state.issues === view) drawIssues();
  });
  const foot = text("div", "issue-reply-foot");
  foot.append(text("span", "issue-meta", t("Posted to GitHub as you, for everyone who can see the issue · Cmd-Enter")), send);
  form.append(box);
  if (view.commentError) form.append(text("p", "empty issues-error", view.commentError));
  form.append(foot);
  return form;
}

/// Starts a conversation about the issue being read: a thread in the project, asked for the way
/// any thread is (where it runs is still chosen), named after the issue, with the issue in the
/// composer. Nothing is sent: the issue is someone else's text, and what to do about it is the
/// person's to say on the first line.
async function startFromIssue(worktree) {
  const view = state.issues;
  if (!view?.issue || view.starting) return;
  view.starting = true;
  drawIssues();
  let draft = null;
  try {
    draft = await invoke("issue_draft", { root: view.root, number: view.number });
  } catch (error) {
    report(issueTrouble(error).message);
  }
  view.starting = false;
  drawIssues();
  if (!draft) return;
  state.fromIssue = draft;
  await startIn(view.root, worktree, true);
  // Not taken: the dialog was dismissed, or the thread could not be made.
  state.fromIssue = null;
  if (!draft.taken) return;
  const box = el("message");
  box.focus?.();
  box.setSelectionRange?.(0, 0);
  box.scrollTop = 0;
  report(t("The issue is in the message box. Say what should be done with it, then send."));
}

/// A thread just made for an issue takes the issue's name and its text, before it is drawn.
async function adoptIssue(id) {
  const draft = state.fromIssue;
  state.fromIssue = null;
  if (!draft || !id) return;
  draft.taken = true;
  await call("rename_thread", { thread: id, title: draft.title });
  closeIssues();
  leaveOffice();
  syncDraft(id);
  const box = el("message");
  box.value = draft.text;
  box.style.height = "auto";
  if (box.scrollHeight) box.style.height = `${box.scrollHeight}px`;
}

// Git ------------------------------------------------------------------------
// A checkout's git on one screen, read from the disk when it is looked at: where it is and what is
// changed, its worktrees and branches, and the recent history drawn as the lines git draws.
const GIT_ROW = 24;
const GIT_LANE = 14;
const GIT_HUES = [210, 150, 30, 280, 340, 90, 190, 50];
const gitHue = (lane) => `hsl(${GIT_HUES[lane % GIT_HUES.length]} 60% 58%)`;

/// Where each commit sits and where the lines go, newest first: a lane is a line waiting for the
/// commit it expects, a commit takes the lane that expects it (or a free one), and hands the lane on
/// to its first parent; further parents take lanes of their own.
function gitLayout(commits) {
  let lanes = [];
  return commits.map((commit) => {
    let col = lanes.indexOf(commit.hash);
    const fresh = col < 0;
    if (fresh) {
      col = lanes.indexOf(null);
      if (col < 0) {
        col = lanes.length;
        lanes.push(commit.hash);
      } else {
        lanes[col] = commit.hash;
      }
    }
    const before = lanes.slice();
    // Lines that were all waiting for this commit end at it.
    const joining = lanes.map((hash, lane) => (hash === commit.hash && lane !== col ? lane : -1)).filter((lane) => lane >= 0);
    for (const lane of joining) lanes[lane] = null;
    const [first, ...others] = commit.parents;
    lanes[col] = first ?? null;
    const forks = [];
    for (const parent of others) {
      let lane = lanes.indexOf(parent);
      if (lane < 0) {
        lane = lanes.indexOf(null);
        if (lane < 0) {
          lane = lanes.length;
          lanes.push(parent);
        } else {
          lanes[lane] = parent;
        }
      }
      forks.push(lane);
    }
    while (lanes.length && lanes[lanes.length - 1] === null) lanes.pop();
    return { col, fresh, before, joining, forks, after: lanes.slice() };
  });
}

function gitRow(commit, place, width, onOpen) {
  const row = text("div", "git-commit");
  row.dataset.hash = commit.hash;
  const svg = svgNode("svg", { width, height: GIT_ROW, viewBox: `0 0 ${width} ${GIT_ROW}` }, "gutter");
  const x = (lane) => lane * GIT_LANE + GIT_LANE / 2 + 2;
  const mid = GIT_ROW / 2;
  const line = (d, lane) => {
    const path = svgNode("path", { d, stroke: gitHue(lane) }, "git-line");
    svg.append(path);
  };
  // The lines that pass this row, whole; the one into the commit from above, the ones out of it below.
  place.before.forEach((hash, lane) => {
    if (hash === null || lane === place.col || place.joining.includes(lane)) return;
    line(`M${x(lane)},0 V${GIT_ROW}`, lane);
  });
  if (!place.fresh) line(`M${x(place.col)},0 V${mid}`, place.col);
  if (place.after[place.col] !== null && place.after[place.col] !== undefined) line(`M${x(place.col)},${mid} V${GIT_ROW}`, place.col);
  for (const lane of place.joining) line(`M${x(lane)},0 C${x(lane)},${mid} ${x(place.col)},${mid} ${x(place.col)},${mid}`, lane);
  for (const lane of place.forks) line(`M${x(place.col)},${mid} C${x(place.col)},${GIT_ROW} ${x(lane)},${mid} ${x(lane)},${GIT_ROW}`, lane);
  const node = svgNode("circle", { cx: x(place.col), cy: mid, r: 4, fill: gitHue(place.col) }, "git-node");
  svg.append(node);
  row.append(svg);
  const words = text("div", "git-words");
  for (const name of commit.refs) {
    const head = name.startsWith("HEAD");
    const shown = name.replace(/^HEAD -> /, "").replace(/^tag: /, "");
    const chip = text("span", "git-ref", shown);
    chip.dataset.kind = name.startsWith("tag: ") ? "tag" : head ? "head" : name.includes("/") ? "remote" : "branch";
    words.append(chip);
  }
  words.append(text("span", "git-subject", commit.subject));
  words.append(text("span", "git-hash", commit.hash.slice(0, 7)));
  if (commit.at) words.append(text("span", "git-when", since(commit.at * 1000)));
  row.append(words);
  row.addEventListener("click", onOpen);
  menuOn(row, () => [
    { key: "open", label: "Show commit", icon: "eye", run: onOpen },
    "sep",
    { key: "copy-hash", label: "Copy commit hash", icon: "copy", run: () => copyText(commit.hash) },
    { key: "copy-subject", label: "Copy subject", icon: "copy", run: () => copyText(commit.subject) },
  ], { selectable: true });
  return row;
}

async function drawGit() {
  const host = el("pane-git");
  const id = state.workspace ? workspaceId(state.workspace) : state.thread;
  if (!host || !id) return;
  const git = await call("git_overview", { thread: id });
  const now = state.workspace ? workspaceId(state.workspace) : state.thread;
  if (!git || now !== id) return;
  host.replaceChildren();
  const head = text("div", "git-head");
  head.append(drawn("git-branch", "icon"));
  head.append(text("b", null, git.branch || t("detached")));
  const changed = [
    [git.staged, "staged"],
    [git.unstaged, "unstaged"],
    [git.untracked, "untracked"],
  ].filter(([n]) => n > 0);
  head.append(text("span", "git-state", changed.length ? changed.map(([n, word]) => `${n} ${t(word)}`).join(" · ") : t("clean")));
  host.append(head);

  const section = (title, count) => {
    const node = text("section", "git-section");
    node.append(text("h4", null, count === undefined ? title : `${title} · ${count}`));
    host.append(node);
    return node;
  };
  if (git.worktrees.length > 1) {
    const list = section(t("Worktrees"), git.worktrees.length);
    for (const tree of git.worktrees) {
      const row = text("div", "git-item");
      row.dataset.current = String(tree.current);
      row.append(text("span", "git-name", tree.branch || t("detached")));
      if (tree.primary) row.append(text("span", "badge", t("primary")));
      row.append(text("span", "git-path", tree.path.split("/").filter(Boolean).pop() || tree.path));
      row.append(text("span", "git-hash", tree.head));
      list.append(row);
    }
  }
  if (git.branches.length) {
    const list = section(t("Branches"), git.branches.length);
    for (const branch of git.branches) {
      const row = text("div", "git-item");
      row.dataset.current = String(branch.current);
      row.append(text("span", "git-name", branch.name));
      row.append(text("span", "git-subject", branch.subject));
      row.append(text("span", "git-hash", branch.head));
      list.append(row);
    }
  }
  const history = section(t("History"));
  if (!git.commits.length) {
    history.append(text("p", "empty", t("No commits yet.")));
    return;
  }
  const placed = gitLayout(git.commits);
  const width = Math.max(1, ...placed.map((p) => Math.max(p.before.length, p.after.length, p.col + 1, ...p.forks.map((f) => f + 1)))) * GIT_LANE + 4;
  const graph = text("div", "git-graph");
  git.commits.forEach((commit, index) => {
    const detail = text("pre", "git-detail");
    detail.hidden = true;
    const row = gitRow(commit, placed[index], width, async () => {
      detail.hidden = !detail.hidden;
      if (detail.hidden || detail.childElementCount || detail.textContent) return;
      detail.textContent = (await call("git_show", { thread: id, hash: commit.hash })) || "";
    });
    graph.append(row, detail);
  });
  history.append(graph);
}

async function select(id) {
  leaveOffice();
  closeSettings();
  closeActivity();
  closeAssistant();
  closeIssues();
  if (id !== state.thread) {
    closeMember();
    state.members = [];
    el("interrupt").hidden = true;
  }
  state.workspace = null;
  state.thread = id;
  syncDraft();
  await call("seen", { thread: id, notifications: document.hasFocus?.() ?? true });
  await refresh(true);
}

// A local action only. Never interpret a login link, command or account
// supplied in an assistant message. The list comes from the scheduler.
let loginNames = [];
let loginRequests = [];
let openingLogin = false;
let loginRead = 0;
let loginDismissed = "";
let messageLogin = null;
let loginReadAt = 0;
let activeLoginAgents = new Set();
let loginReturnBusy = false;

// A notice belongs to a particular seat, not everyone who has ever used
// the same agent. Shared profiles have one button per account in each view.
function loginNote(item) {
  return item.kind === "note" && item.key === "login_request" && item.seat_id &&
    Number.isSafeInteger(item.seq) && typeof item.data?.agent === "string" && item.data.agent.length > 0 &&
    Number.isSafeInteger(item.data.observed_at) && item.data.observed_at > 0;
}

function pendingFor(item) {
  if (!loginNote(item)) return null;
  const { agent, observed_at } = item.data;
  return loginRequests.find((request) => request.agents.includes(agent) &&
    (request.observations?.[agent] ?? (request.agents.length === 1 && request.observed_at)) === observed_at);
}

// Compute the timeline, thread menu and banner from the same observation.
// Each view has one active action per shared account, even with several seats.
function collectLogins(items) {
  const latest = new Map();
  const turns = new Set();
  const pending = new Set();
  const members = new Set();
  let seq;
  for (const item of items) {
    if (!loginNote(item)) continue;
    seq = item.seq;
    turns.add(item.turn);
    const request = pendingFor(item);
    if (request) {
      pending.add(item.turn);
      if (item.member) members.add(lowered(item.member));
    }
    latest.set(request || `${item.turn}:${item.seat_id}:${item.data.agent}`, item.seq);
  }
  return { seq, turns, pending, members, posts: new Set(latest.values()) };
}

const needsLogin = (member) => state.conversationLogins?.members.has(lowered(member?.name));
const LOGIN_LABELS = new Map([["claude", "Claude"], ["codex", "Codex"], ["grok-build", "Grok"],
  ["cursor", "Cursor"], ["gemini", "Gemini"], ["muse-code", "Muse Code"], ["muse", "Muse Code"]]);

// Compose the same A2UI primitives as a member reply. The native action
// lives only in this closure, outside the serializable A2UI catalog.
function loginPost(thread, item, inMember = false) {
  const seat = thread.seats.find((s) => s.seat_id === item.seat_id);
  const from = [item, inMember, pendingFor(item), messageLogin, openingLogin, state.agents.find((a) => a.id === item.data.agent)?.provider,
    seat && [seat.member, seat.lead, seat.agent, seat.model], memberOf(item.member || seat?.member)?.provider];
  return drawnFrom(`login\n${item.seq}`, from, () => makeLoginPost(thread, item, inMember));
}
function makeLoginPost(thread, item, inMember) {
  const id = thread.thread.id;
  const agent = item.data.agent;
  const seat = thread.seats.find((s) => s.seat_id === item.seat_id);
  const member = item.member || seat?.member;
  const profile = state.agents.find((a) => a.id === agent);
  const name = LOGIN_LABELS.get(agent) || agent;
  const who = member || (seat?.lead || item.lane === 0 ? "lead" : item.role || name);
  const voice = {
    who, agent, at: item.at, provider: profile?.provider || item.provider || memberOf(member)?.provider || brandOf(null, agent),
    model: !inMember && seat?.agent === agent ? seat.model : null, openMember: !inMember && member,
  };
  // Keep the reason for the interruption in the history. A closed or replaced
  // request cannot be used to renew the account or start a different login.
  const request = pendingFor(item);
  if (!request) {
    const history = post({ ...voice, content: text("span", "muted", t("I paused here because {name} needed a sign-in.").replace("{name}", name)) }, false);
    history.classList.add("login-post");
    return history;
  }
  const busy = messageLogin?.thread === id && request.agents.includes(messageLogin.agent);
  const button = busy ? (openingLogin ? t("Opening Terminal…") : t("Continue in Terminal")) : t("Log in");
  const hint = busy ? t("Follow the instructions in Terminal, then ask me to continue.")
    : agent === "muse-code" || agent === "muse"
      ? t("Select Log in to start Muse in Terminal. Approve the device in your browser, then ask me to continue.")
      : t("Select Log in to start sign-in in Terminal. When done, ask me to continue.");
  const data = {
    surfaceId: "login-" + item.seq,
    components: [
      { id: "root", component: "Row", align: "center", children: ["copy", "login"] },
      { id: "copy", component: "Column", children: ["title", "hint"] },
      { id: "title", component: "Text", variant: "h4", text: t("I need you to sign in to {name}.").replace("{name}", name) },
      { id: "hint", component: "Text", variant: "caption", text: hint },
      { id: "login", component: "Button", child: "action", variant: "primary",
        "@accessibility": { label: busy ? button : t("Log in to {name}").replace("{name}", name) } },
      { id: "action", component: "Row", align: "center", children: ["lock", "label"] },
      { id: "lock", component: "Icon", name: "lock" },
      { id: "label", component: "Text", text: button },
    ],
  };
  const content = surface({ thread_id: id, data }, !messageLogin, () => startMessageLogin(id, item));
  content.classList.add("login-card");
  content.setAttribute("aria-label", "Orochi · " + t("Sign in to continue"));
  const node = post({ ...voice, content }, false);
  node.classList.add("login-post");
  node.dataset.login = String(item.seq);
  return node;
}

function redrawLogins() {
  if (!state.thread || state.workspace || state.view?.thread.id !== state.thread) return;
  drawTimeline(state.view, state.said);
  drawThreadsControl();
  if (state.member) void drawMember(state.view);
}

async function startMessageLogin(thread, item) {
  if (openingLogin || messageLogin || state.thread !== thread || !pendingFor(item)) return;
  openingLogin = true;
  const target = { thread, agent: item.data.agent };
  messageLogin = target;
  redrawLogins();
  try {
    const opened = await invoke("login_from_message", { thread, seq: item.seq });
    if (!opened) {
      messageLogin = null;
      report(t("This sign-in request is no longer pending."));
      await refreshLogins();
    } else {
      report(t("Finish signing in in Terminal, then continue here."));
      // Terminal may open on a different desktop without changing focus.
      // The CLI still guards the login with its cross-window lock.
      setTimeout(() => {
        if (messageLogin === target) void refreshLogins(true);
      }, 5000);
    }
  } catch (error) {
    messageLogin = null;
    report(String(error));
  } finally {
    openingLogin = false;
    redrawLogins();
  }
}

async function refreshLogins(returned = false) {
  const read = ++loginRead;
  loginReadAt = Date.now();
  const requests = await call("pending_logins", {});
  if (read !== loginRead) return;
  if (!Array.isArray(requests)) {
    if (returned && messageLogin && !openingLogin) {
      messageLogin = null;
      redrawLogins();
    }
    return;
  }
  const changed = JSON.stringify(loginRequests) !== JSON.stringify(requests);
  loginRequests = requests;
  loginNames = requests.flatMap((request) => request.agents);
  if (!loginNames.length && el("notice").textContent === t("Finish signing in in Terminal, then continue here.")) report("");
  const release = (changed || returned) && messageLogin && !openingLogin;
  if (release) messageLogin = null;
  if (changed || release) redrawLogins();
  drawLoginBanner();
}

function drawLoginBanner() {
  const box = el("login-requests");
  const names = loginNames.join(", ");
  const notice = JSON.stringify(loginRequests.map(({ agents, observed_at }) => [agents, observed_at]));
  if (!names) loginDismissed = "";
  const inline = state.view?.thread.id === state.thread && !state.workspace && state.conversationLogins?.pending.size > 0;
  box.hidden = !names || notice === loginDismissed || (inline && loginRequests.length === 1);
  box.replaceChildren();
  if (box.hidden) return;
  const copy = text("div", "login-copy");
  const count = loginNames.length > 3 ? " (" + loginNames.length + ")" : "";
  const title = text("span", null, t("Sign in to continue") + count + " · " + names);
  title.title = names;
  copy.append(title);
  copy.append(text("small", null, t("Each agent handles sign-in in Terminal.")));
  const sign = text("button", "primary", t(inline ? "Sign in together…" : "Sign in…"));
  sign.type = "button";
  sign.addEventListener("click", () => startLogin());
  const later = text("button", null, t("Later"));
  later.type = "button";
  later.addEventListener("click", () => {
    loginDismissed = notice;
    box.hidden = true;
  });
  box.append(copy, sign, later);
}

async function startLogin(agent = null) {
  if (openingLogin || messageLogin) return;
  if (agent !== null && agent !== "--all" && !/^[a-zA-Z0-9_-]+(?:[ \t]+[a-zA-Z0-9_-]+)*$/.test(agent)) {
    report(t("Use /login, /login <agents> or /login --all."));
    return;
  }
  openingLogin = true;
  try {
    if (!agent) {
      await refreshLogins();
      if (!loginNames.length) {
        report(t("No pending sign-ins. Use /login <agent> to choose one."));
        return;
      }
    }
    await invoke("setup_login", { agent });
    const targets = agent === "--all"
      ? []
      : agent
        ? agent.split(/[ \t]+/).filter(Boolean)
        : loginNames.slice();
    for (const id of targets) activeLoginAgents.add(id);
    report(t("Finish signing in in Terminal, then continue here."));
  } catch (error) {
    report(String(error));
  } finally {
    openingLogin = false;
  }
}

// One read of another computer at a time.
const peerRead = { busy: false, next: 0, down: "" };

/// The state of the link to another computer, said on the notice line while it is down and taken
/// away, if it is still what stands there, once it is back.
function peerLink({ connected, error }) {
  const down = connected || !error ? "" : peerSaid(error);
  if (down === peerRead.down) return;
  if (down) report(down);
  else if (el("notice").textContent === peerRead.down) report("");
  peerRead.down = down;
}

function navigationOf(projects, residents) {
  const theirs = new Set(residents.map((resident) => resident.thread_id));
  const homes = new Set(residents.map((resident) => resident.home));
  return projects.flatMap((project) => {
    const threads = project.threads.filter((thread) => !theirs.has(thread.id));
    if (!threads.length && homes.has(project.root)) return [];
    return [threads.length !== project.threads.length ? { ...project, threads } : project];
  });
}

async function refresh(full) {
  syncDraft();
  const [projects, prompts, folders, residents] = await Promise.all([
    call("sidebar", { limit: 30, archived: state.archived }),
    call("open_prompts", {}),
    call("folders", {}),
    call("residents", {}),
  ]);
  // The other computer did not answer: what was drawn stays, and the link says so.
  if (PEER && !projects) return;
  state.projects = projects || [];
  state.prompts = prompts || [];
  state.residents = residents ?? state.residents;
  // Residents use ordinary thread records for their history and activity. Their conversations
  // open via Assistant, while any ordinary threads in the same folder retain project navigation.
  const privateRoots = new Set(state.residents.map((resident) => resident.home));
  state.navigationProjects = navigationOf(state.projects, state.residents);
  for (const project of state.navigationProjects) privateRoots.delete(project.root);
  state.folders = (folders || []).filter((folder) => !privateRoots.has(folder.root));
  // The list is what the person opened the window for: it is drawn as soon as it is read, and
  // again once the seats and tasks that mark it are known. Nothing slower stands before it.
  if (!state.firstPaint) {
    state.firstPaint = true;
    // A CLI sign-in can finish while Orochi is closed. Reconcile persisted requests on
    // startup too; waiting for a login button click or a focus transition misses that case.
    void refreshAfterLoginReturn();
    state.tasks = state.tasks || [];
    drawSidebar();
  }
  state.live = (await call("live_seats", {})) || [];
  state.tasks = (await call("live_tasks", {})) || [];
  state.mentions = (await call("mentions", {})) || [];
  await notify();
  // The accounts change when a probe runs, not when a key is pressed: read at most twice a
  // minute, and never waited for. A probe starts the vendor's own CLI and takes seconds; the
  // conversation and the list do not stand behind it, and the status bar fills in when it is in.
  if (Date.now() - state.agentsAt > 30000) void refreshAccountUsage();
  drawStatus();
  // Not awaited: the check runs `node --version` and asks the login shell, and the
  // conversation should not wait a second for it. The dialog opens over whatever is drawn.
  checkSetup();
  // A conversation chosen by any route leaves the checkout; none is chosen for one that is open.
  if (state.workspace && state.thread) state.workspace = null;
  if (!state.thread && !state.workspace) {
    state.thread = state.navigationProjects.flatMap((p) => p.threads)[0]?.id || null;
    // A thread chosen here was not on screen a moment ago, whatever the feed said moved:
    // drawing the list without drawing the conversation leaves a window that lists one
    // thing and shows another.
    full = full || state.thread !== null;
  }
  markPages();
  drawSidebar();
  folderLabel();
  // An open panel follows what it is showing; it never takes the conversation's place.
  if (state.panel || state.settings) await drawScreen();
  if (state.office && !state.settings) {
    await readChatter();
    drawOffice();
  }

  if (state.workspace) {
    el("app").dataset.resident = "false";
    el("app").dataset.brain = "false";
    el("panel-toggle").hidden = true;
    if (full) await drawWorkspace();
    return;
  }
  paneMode(false);
  if (!state.thread) {
    el("app").dataset.resident = "false";
    el("app").dataset.brain = "false";
    el("panel-toggle").hidden = true;
    showSandbox(null);
    el("thread-title").textContent = "Nothing selected";
    el("timeline").replaceChildren(
      text("p", "empty", t("Choose a folder below to start working in it.")),
    );
    return;
  }
  if (!full) return;
  const workViewAt = Date.now();
  const requestedThread = state.thread;
  const thread = await readThread(requestedThread);
  if (!thread || state.thread !== requestedThread) return;
  state.resident = state.residents.find((resident) => resident.thread_id === thread.thread.id) || null;
  el("app").dataset.resident = String(Boolean(state.resident));
  const brain = isBrain(state.resident?.name);
  const wasPinned = chatPinned();
  el("app").dataset.brain = String(brain);
  if (wasPinned !== chatPinned()) {
    layoutGroups();
    drawTabs();
  }
  el("message").placeholder = t(brain ? "Message Orochi Brain…" : "Message…");
  state.where = state.resident ? "" : `${thread.thread.project} · ${thread.thread.branch || "—"}`;
  el("thread-where").textContent = state.where;
  await drawPlace(thread.thread.cwd);
  if (state.thread !== requestedThread) return;
  // The first message names it; until then it is a conversation you have not started.
  el("thread-title").textContent = state.resident
    ? residentLabel(state.resident.name)
    : thread.thread.title || t("New conversation");
  const waitingForQuota = thread.thread.status === "held";
  el("thread-status").textContent = t(STATES[thread.thread.status] || thread.thread.status);
  el("thread-status").title = waitingForQuota && thread.thread.held_until
    ? new Date(thread.thread.held_until * 1000).toLocaleString() : "";
  state.cwd = thread.thread.cwd;
  el("interrupt").hidden = thread.thread.status !== "working" && !waitingForQuota;
  el("interrupt").textContent = t(waitingForQuota ? "Cancel wait" : "Stop");
  el("level-picker").hidden = false;
  if (el("level-menu").hidden) showLevel(thread.level);
  // A host can stop while this window stays open — its machine sleeps, it is killed, it
  // crashes — and nothing else here would notice: the turn would claim to be running for ever
  // under an agent that is not there. Looked at on every pass.
  const watch = await call("watch", { thread: thread.thread.id });
  if (watch?.lost) {
    report(t("The agent running this conversation stopped; the turn was left unfinished."));
  }
  if (watch?.queued) await call("ensure_host", { thread: thread.thread.id });
  // The room is read first: what the agents said to each other is part of the conversation,
  // so the conversation cannot be drawn without it.
  // One snapshot for the member, team, work and plan panes. Avoid multiple
  // complete team queries on each streamed change, especially on a remote host.
  const [room, snapshot] = await Promise.all([
    call("room", { thread: thread.thread.id }), call("team", { thread: thread.thread.id }),
  ]);
  const team = snapshot || {};
  const members = team.members || (await call("members", { thread: thread.thread.id })) || [];
  if (state.thread !== requestedThread) return;
  const said = room || [];
  state.said = said;
  state.members = members;
  state.view = thread;
  state.workViewAt = workViewAt;
  drawTimeline(thread, said);
  drawResident(thread);
  drawThreadsControl();
  if (state.member) await drawMember(thread, team);
  if (state.view !== thread) return;
  drawTeam(thread, team.development);
  drawWork(thread, team);
  drawChanges(thread);
  drawRoom(thread);
  drawBoard(thread, team);
  syncArtifacts();
  // The tree is read again when a turn in this thread ends, the moment it may have moved; a
  // streaming reply re-reads the conversation many times a second and must not re-read it.
  if (state.tree.thread !== thread.thread.id) state.tree = freshTree(thread.thread.id);
  syncTabs(thread.thread.id);
  const ended = state.tree.status === "working" && thread.thread.status !== "working";
  const loginSeq = state.conversationLogins.seq;
  const newLogin = loginSeq && state.loginSeq !== loginSeq;
  state.loginSeq = loginSeq;
  const loginTurn = [thread.thread.id, thread.thread.status, thread.thread.updated_at].join("/");
  if (ended || state.loginTurn !== loginTurn || newLogin) {
    state.loginTurn = loginTurn;
    drawLoginBanner();
    if (newLogin || thread.thread.status !== "working") void refreshLogins();
  }
  state.tree.status = thread.thread.status;
  if (filesShown() && (ended || !state.tree.dirs.has(""))) await drawFiles(true);
  // Looking at a conversation is what makes it read; the office behind it is not looking.
  if (!state.office) await call("seen", { thread: state.thread });
}

// Files the next message carries: chosen, dropped or pasted. A chosen or dropped file goes as
// the path it already has; pasted bytes (a screenshot) are kept beside the conversation first.
const outgoing = { files: [], host: "composer-files" };
// A reply in a thread carries pictures too; they belong to the thread they were pasted in.
const replyCarried = { files: [], host: "member-files", of: null };
function replyFiles() {
  if (replyCarried.of !== state.replyDraft) {
    replyCarried.of = state.replyDraft;
    replyCarried.files = [];
  }
  return replyCarried;
}
function drawOutgoing(carried = outgoing) {
  const host = el(carried.host);
  host.replaceChildren();
  host.hidden = carried.files.length === 0;
  for (const [index, file] of carried.files.entries()) {
    const chip = text("span", "outgoing-file");
    chip.title = file.path;
    if (file.preview) {
      const image = document.createElement("img");
      image.src = file.preview;
      image.alt = "";
      chip.append(image);
    } else {
      chip.append(drawn(file.image ? "image" : "file"));
    }
    chip.append(text("span", "name", file.name));
    const remove = text("button", "remove", "×");
    remove.type = "button";
    remove.setAttribute("aria-label", `${t("Remove")} ${file.name}`);
    remove.addEventListener("click", () => {
      carried.files.splice(index, 1);
      drawOutgoing(carried);
    });
    chip.append(remove);
    host.append(chip);
  }
}
const IMAGE_NAME = /\.(png|jpe?g|gif|webp|bmp)$/i;
/// A file of this computer, for the message. Another computer is sent the file itself first: a
/// path here names nothing there.
async function attachFile(path) {
  if (!PEER) return addOutgoing(path);
  const thread = state.thread;
  const name = String(path).split(/[\\/]/).pop();
  report(t("Sending {name}…").replace("{name}", name));
  try {
    const kept = await invoke("peer_upload", { key: PEER.key, thread, path });
    report("");
    if (kept && state.thread === thread) addOutgoing(kept, null, name);
  } catch (error) {
    report(t(String(error)));
  }
}
function addOutgoing(path, preview, called, carried = outgoing) {
  if (!path || carried.files.some((f) => f.path === path)) return;
  if (carried.files.length >= 10) {
    report(t("A message carries up to 10 files."));
    return;
  }
  const name = called || String(path).split(/[\\/]/).pop();
  carried.files.push({ path, name, image: IMAGE_NAME.test(name), preview: preview || null });
  drawOutgoing(carried);
}
drawOutgoing();
el("attach").append(drawn("paperclip"));
el("attach").addEventListener("click", async () => {
  if (!state.thread) return;
  const picked = await window.__TAURI__?.dialog?.open({ multiple: true, directory: false, title: t("Attach files") });
  for (const path of [].concat(picked || [])) await attachFile(path);
});
/// The pictures copied words carry: a page, a note or a chat is copied as HTML whose pictures are
/// `<img>`s. Only their addresses are read; none of the HTML is ever put in the page.
function picturesIn(html) {
  const found = [];
  for (const [, , double, single] of String(html || "").matchAll(/<img\b[^>]*?\bsrc\s*=\s*("([^"]*)"|'([^']*)')/gi)) {
    const src = (double ?? single ?? "").replace(/&amp;/g, "&").trim();
    if (/^(data:image\/|https:\/\/)/i.test(src) && !found.includes(src)) found.push(src);
  }
  return found;
}
/// Whether what was copied has words of its own beside its pictures. A copied picture brings
/// its address as text, and a copied file its name: neither is something the person wrote.
function pastedWords(words, html, files) {
  const lines = String(words || "").split("\n").map((line) => line.trim()).filter(Boolean);
  if (!lines.length) return false;
  if (files.length && lines.every((line) => files.some((file) => file.name === line))) return false;
  if (!html) return !files.length || !/^https?:\/\/\S+$/.test(lines.join(""));
  const said = html.replace(/<(style|script)\b[\s\S]*?<\/\1>/gi, "").replace(/<[^>]*>/g, "").replace(/&nbsp;/g, " ");
  return Boolean(said.trim());
}
/// A tracking pixel or a spacer is not a picture anyone meant to send.
const worthSending = (data) =>
  new Promise((resolve) => {
    if (typeof Image !== "function") return resolve(true);
    const probe = new Image();
    probe.onload = () => resolve(probe.naturalWidth >= 24 && probe.naturalHeight >= 24);
    probe.onerror = () => resolve(false);
    probe.src = data;
  });
// A screenshot or a copied image has no file: its bytes are kept and the kept file is sent.
// Words copied with pictures are pasted as words, and their pictures go with the message.
const takesPictures = (box, into) => el(box).addEventListener("paste", async (event) => {
  const clipboard = event.clipboardData;
  const files = [...(clipboard?.items || [])].filter((item) => item.kind === "file").map((item) => item.getAsFile()).filter(Boolean);
  const html = clipboard?.getData?.("text/html") || "";
  // Where the clipboard carries the bytes, the HTML's pictures are those same ones.
  const linked = files.length ? [] : picturesIn(html);
  const thread = state.thread;
  if ((!files.length && !linked.length) || !thread) return;
  if (!pastedWords(clipboard?.getData?.("text/plain"), html, files)) event.preventDefault();
  const carried = into();
  const keep = async (name, base64, preview) => {
    const path = await call("keep_upload", { thread, name, data: base64 });
    if (path && state.thread === thread && into() === carried) addOutgoing(path, preview, null, carried);
    return Boolean(path);
  };
  for (const blob of files) {
    const data = await new Promise((resolve) => {
      const reader = new FileReader();
      reader.onload = () => resolve(String(reader.result || ""));
      reader.onerror = () => resolve("");
      reader.readAsDataURL(blob);
    });
    const base64 = data.slice(data.indexOf(",") + 1);
    if (base64) await keep(blob.name || "pasted", base64, blob.type?.startsWith("image/") ? data : null);
  }
  let lost = 0;
  for (const src of linked.slice(0, 10)) {
    let data = src;
    if (!/^data:/i.test(src)) {
      const fetched = await invoke("fetch_picture", { url: src }).catch(() => null);
      data = fetched?.data ? `data:${fetched.mime};base64,${fetched.data}` : "";
    }
    const base64 = /;base64,/i.test(data) ? data.slice(data.indexOf(",") + 1) : "";
    if (!base64) lost += 1;
    else if (await worthSending(data)) lost += (await keep("pasted", base64, data)) ? 0 : 1;
  }
  if (lost) report(t("Some pasted pictures could not be read."));
});
takesPictures("message", () => outgoing);
takesPictures("member-reply", replyFiles);
// Files dropped on the window go with the message being written, as they would onto a chat.
// Listened for on this window alone: a drop is told to every window that asks for any.
window.__TAURI__?.event?.listen?.("tauri://drag-drop", async (event) => {
  if (!state.thread || el("composer").hidden) return;
  el("message").focus?.();
  for (const path of event.payload?.paths || []) await attachFile(path);
}, { target: PEER ? `peer-${PEER.key}` : "main" });

// What is being written belongs to the conversation it was written in: leaving one keeps its
// words and files for the return, and they outlive the window (the words; a file is a path).
const drafts = { of: null, kept: new Map() };
function syncDraft(to = state.thread) {
  if (drafts.of === to) return;
  const box = el("message");
  if (drafts.of) {
    const words = box.value;
    if (words.trim() || outgoing.files.length) drafts.kept.set(drafts.of, { words, files: outgoing.files });
    else drafts.kept.delete(drafts.of);
    if (words.trim()) remember(`draft:${drafts.of}`, words);
    else forgetDraft(drafts.of);
  }
  drafts.of = to;
  const kept = to ? drafts.kept.get(to) : null;
  const stored = to ? remembered(`draft:${to}`) : "";
  box.value = kept?.words ?? (typeof stored === "string" ? stored : "");
  outgoing.files = kept?.files ?? [];
  drawOutgoing();
  closeMentions();
  sizeBox(box);
}
function forgetDraft(thread) {
  try {
    localStorage.removeItem?.(`draft:${thread}`);
  } catch {
    // Storage that cannot be written was not written to either.
  }
}
function sizeBox(box) {
  if (!box.style) return;
  box.style.height = "auto";
  if (box.scrollHeight) box.style.height = `${box.scrollHeight}px`;
}

// `/` at the start of a message: what the window can do, said in a word. A command acts on
// the window and is never sent; anything else starting with `/` is a message like any other.
const SLASH = [
  ["new", "Start a new conversation here", () => press(el("new-thread"))],
  ["login", "Sign in to pending agents", () => startLogin()],
  ["stop", "Stop the agent", () => stopThread()],
  ["terminal", "Open a terminal tab", () => openTerminalTab()],
  ["browser", "Open a browser tab", () => openBrowserTab()],
  ["simulator", "Open the simulator", () => openSimulatorTab()],
  ["file", "Find a file", () => openQuickOpen()],
  ["files", "Show files", () => showPane("files")],
  ["changes", "Show changes", () => showPane("changes")],
  ["board", "Show the board", () => showPane("board")],
  ["team", "Show the team", () => showPane("team")],
  ["work", "Show the work", () => showPane("work")],
  ["split", "Split or join the view", () => toggleSplit()],
  ["search", "Search conversations, files and commands", () => openPanel("search")],
  ["settings", "Settings", () => openPanel("settings")],
  ["shortcuts", "Keyboard shortcuts", () => openShortcuts()],
].filter(([word]) => !PEER || !["login", "terminal", "browser", "simulator", "settings"].includes(word));
function slashQuery(box) {
  const found = box.value.match(/^\/([a-z]*)$/);
  return found ? found[1] : null;
}
function runSlash(name) {
  const command = SLASH.find(([word]) => word === name);
  if (!command) return false;
  const box = el("message");
  box.value = "";
  sizeBox(box);
  closeMentions();
  command[2]();
  return true;
}

// What was sent from this box, newest last: Up in an empty box brings the last one back.
const sentBefore = { list: [], at: -1 };

let lastSent = Promise.resolve();
el("composer").addEventListener("submit", async (event) => {
  event.preventDefault();
  const box = el("message");
  const value = box.value.trim();
  if (/^\/login(?:\s|$)/.test(value)) {
    box.value = "";
    sizeBox(box);
    closeMentions();
    drafts.kept.delete(state.thread);
    if (state.thread) forgetDraft(state.thread);
    await startLogin(value.slice(6).trim() || null);
    return;
  }
  if (/^\/[a-z]+$/.test(value) && runSlash(value.slice(1))) return;
  const files = outgoing.files.map((f) => f.path);
  if ((!value && !files.length) || !state.thread) return;
  if (value) sentBefore.list.push(value);
  sentBefore.at = -1;
  box.value = "";
  box.style.height = "auto";
  outgoing.files = [];
  drawOutgoing();
  closeMentions();
  drafts.kept.delete(state.thread);
  forgetDraft(state.thread);
  // Writing is reading everything above it: the "New" line goes, and the view goes down to
  // what was just sent, as a chat does.
  state.since = null;
  state.sent = true;
  // A post naming a member reaches that member directly; it is a turn for the lead only when
  // it names no one, the lead, or everyone.
  const named_ = mentionedIn(value);
  // One at a time, in the order they were written: the core takes calls side by side. To the
  // conversation it was written in, whichever is open once its turn comes.
  const thread = state.thread;
  const sent = lastSent.then(async () => {
    if (named_.members.length) await call("say", { thread, to: null, text: value, member: null, files });
    if (!named_.members.length || named_.lead) await call("send", { thread, text: value, files });
  });
  lastSent = sent;
  await sent;
  // A message is only a row until something runs it.
  await call("ensure_host", { thread });
  await refresh(true);
});

// Typing is the moment to start what the message will wait for: the thread's host starts the
// decision model and a stopped sandbox VM while the person is still writing. At most once a
// minute per thread; a thread that already has a host is left as it is.
const warmed = new Map();
el("message").addEventListener("input", (event) => {
  event.target.style.height = "auto";
  event.target.style.height = `${event.target.scrollHeight}px`;
  const thread = state.thread;
  if (!thread || !event.target.value.trim() || event.target.value.trimStart().startsWith("/") || Date.now() - (warmed.get(thread) ?? 0) < 60_000) return;
  warmed.set(thread, Date.now());
  capped(warmed, 50);
  invoke("ensure_host", { thread }).catch(() => {});
});

// Cmd-Enter sends; Enter is a new line. A message here is often several lines of thinking,
// and the terminal console's Enter is not this window's to copy: there, a stray Enter starts
// over at a prompt, and here it would send half a thought to an agent.
el("message").addEventListener("keydown", (event) => {
  const box = event.target;
  if (event.key === "Enter" && (event.metaKey || event.ctrlKey)) {
    event.preventDefault();
    el("composer").requestSubmit();
    return;
  }
  if (event.isComposing || event.metaKey || event.ctrlKey || event.altKey) return;
  // The picker has the arrows and Esc while it is open.
  if (picker.box === box && picker.items.length) return;
  const empty = !box.value;
  if (event.key === "ArrowUp" && (empty || sentBefore.at >= 0) && sentBefore.list.length) {
    event.preventDefault();
    sentBefore.at = sentBefore.at < 0 ? sentBefore.list.length - 1 : Math.max(0, sentBefore.at - 1);
    box.value = sentBefore.list[sentBefore.at];
    sizeBox(box);
  } else if (event.key === "ArrowDown" && sentBefore.at >= 0) {
    event.preventDefault();
    sentBefore.at += 1;
    if (sentBefore.at >= sentBefore.list.length) sentBefore.at = -1;
    box.value = sentBefore.at < 0 ? "" : sentBefore.list[sentBefore.at];
    sizeBox(box);
  } else if (event.key === "Escape" && empty && state.thread && !el("interrupt").hidden) {
    // As in the terminal console: Esc with nothing typed stops the turn.
    event.preventDefault();
    stopThread();
  } else if (event.key.length === 1) {
    sentBefore.at = -1;
  }
});

function stopThread(thread = state.thread, row = state.view?.thread) {
  if (!thread) return;
  if (row?.status === "held" && row.held_since != null) {
    return call("cancel_wait", { thread, since: row.held_since });
  }
  return call("interrupt", { thread });
}
el("interrupt").addEventListener("click", () => stopThread());

// A newer version of the window, offered as soon as it is found while it downloads behind the
// card (its signature is checked before anything is installed); "Update" pressed early waits
// for the download. The backend asks again while a version waits, so a release that comes out
// meanwhile replaces it and "Update" goes to the newest in one step. Put away, a version stays
// away until a newer one or the next launch. Looked for hourly and when the window comes back
// (at most every ten minutes); a failed look is tried again in ten minutes.
const update = { dismissed: null, installing: false, retry: null, follow: null, looked: 0 };
const UPDATE_RETRY_MS = 10 * 60 * 1000;
async function checkUpdate() {
  if (update.installing) return;
  clearTimeout(update.retry);
  clearTimeout(update.follow);
  update.looked = Date.now();
  let ready = null;
  try {
    ready = await invoke("update_check", {});
  } catch {
    update.retry = setTimeout(checkUpdate, UPDATE_RETRY_MS);
    return;
  }
  if (!ready) {
    el("update").hidden = true;
    return;
  }
  if (ready.version === update.dismissed) return;
  const version = `v${ready.version}`;
  el("update-ready").textContent = ready.downloaded
    ? t("Orochi {version} is ready.").replace("{version}", version)
    : t("Orochi {version} is available.").replace("{version}", version);
  const keep = ready.conversations_keep
    ? t(ready.terminals > 0 ? "Conversations keep running; open terminals close." : "Conversations keep running.")
    : ready.terminals > 0 ? t("Open terminals close.") : "";
  const fetching = ready.failed
    ? t("The download failed; it will be tried again.")
    : ready.downloaded ? ""
    : ready.progress == null ? t("Downloading…")
    : t("Downloading… {percent}%").replace("{percent}", String(Math.floor(ready.progress * 100)));
  el("update-note").textContent = [fetching, keep].filter(Boolean).join(" ");
  el("update").dataset.version = ready.version;
  el("update").hidden = false;
  if (ready.failed) update.retry = setTimeout(checkUpdate, UPDATE_RETRY_MS);
  else if (!ready.downloaded) update.follow = setTimeout(checkUpdate, 2000);
}
el("update-title").textContent = t("Update available");
el("update-notes").textContent = t("Release notes");
el("update-go").textContent = t("Update");
el("update-close").addEventListener("click", () => {
  update.dismissed = el("update").dataset.version;
  el("update").hidden = true;
  clearTimeout(update.follow);
});
el("update-notes").addEventListener("click", () => call("update_notes", {}));
el("update-go").addEventListener("click", async () => {
  update.installing = true;
  el("update-go").disabled = true;
  el("update-go").textContent = t("Updating…");
  clearTimeout(update.follow);
  try {
    await invoke("update_install", {});
  } catch (error) {
    report(String(error));
    update.installing = false;
    el("update-go").disabled = false;
    el("update-go").textContent = t("Update");
    checkUpdate();
  }
});
setInterval(checkUpdate, 60 * 60 * 1000);
window.addEventListener("focus", () => {
  if (Date.now() - update.looked > UPDATE_RETRY_MS) checkUpdate();
  void refreshAfterLoginReturn();
});

async function refreshAfterLoginReturn() {
  const affected = new Set(activeLoginAgents);
  if (messageLogin?.agent) affected.add(messageLogin.agent);
  await refreshLogins(true);
  // The durable request is the handoff between Orochi and the vendor CLI. It remains the
  // source of truth across app restarts, even when this process did not launch the login.
  for (const agent of loginNames) affected.add(agent);
  if (affected.size && !loginReturnBusy) {
    loginReturnBusy = true;
    try {
      for (const agent of affected) {
        try {
          const answered = await invoke("reconcile_login", { agent });
          if (answered && !answered.failed) {
            activeLoginAgents.delete(agent);
          }
        } catch (error) {
          report(String(error));
        }
      }
      // A successful conformance check can clear a stale request even when
      // the Terminal login command itself did not update Orochi's database.
      await refreshLogins();
    } finally {
      loginReturnBusy = false;
    }
  }
  if (state.setup.open) void drawSetup(true);
  if (state.settings === "roster" || state.settings === "accounts") void drawScreen();
}

// A quiet tick costs one query over the change feed; the conversation is re-read only when
// the feed says this thread moved.
setInterval(async () => {
  if (sideSandbox && !PEER && !document.hidden && !el("side").hidden && !state.resident
    && performance.now() >= sideSandbox.next) void readSandbox();
  // A setup job writes a log, not rows: while one runs, the dialog re-reads it now and then.
  const running = (jobs) => (jobs || []).some((j) => j.exit === null || j.exit === undefined);
  if (state.setup.open && Date.now() - state.setup.at > 1500
    && (running(state.setup.view?.jobs) || running(state.setup.view?.decision_jobs))) {
    await drawSetup(true);
  }
  if (state.settings === "decision" && Date.now() - (state.decisionAt || 0) > 1500
    && running(state.decisionView?.decision_jobs)) {
    await drawScreen();
  }
  // A successful login changes telemetry without appending a conversation row.
  if (loginNames.length && !openingLogin && Date.now() - loginReadAt > (messageLogin ? 2500 : 15000)) void refreshLogins();
  // Over a network a read can outlast many ticks, so one is finished, and a moment let go by,
  // before the next is asked for. What moves meanwhile waits in the link.
  // Here too everything is read again at a change, and an agent's words change it many times a
  // second: three times a second is as fast as anyone reads, and a window nobody can see only
  // has to notice what it should announce.
  if (peerRead.busy || performance.now() < peerRead.next) return;
  peerRead.busy = true;
  try {
    const changed = await call("changed", {});
    if (!changed) return;
    if (changed.length === 0) return;
    await refresh(changed.includes(state.thread));
    peerRead.next = performance.now() + (outOfSight() ? 2000 : PEER ? 700 : 300);
  } finally {
    peerRead.busy = false;
  }
}, 200);

// Where the work already happens: the open thread's folder, else the one worked in last.
// Only somewhere that has never been worked in has to be chosen, and then by the system's own
// picker. Opening the composer's menu from up here would put it a screen away from the hand
// that asked for it, and the click that opened it would close it again on its way out.
el("new-thread").addEventListener("click", async (event) => {
  event.stopPropagation();
  closeFolders();
  const open = state.navigationProjects.flatMap((p) => p.threads.map((t) => [p, t]))
    .find(([, t]) => t.id === state.thread);
  const root = open?.[0].root ?? state.workspace?.root ?? state.folders[0]?.root;
  await (root ? startIn(root) : askSpawn(null, null, false));
});

// Somewhere not yet in the list is a project to add, so it is asked for where the list is.
el("add-project").append(drawn("plus", "icon"));
el("add-project").setAttribute("title", t("Add a project"));
el("add-project").setAttribute("aria-label", t("Add a project"));
el("add-project").addEventListener("click", async (event) => {
  event.stopPropagation();
  await addProject();
});

// The page ships English; it says the same words in the window's language before it is read.
for (const [id, word] of Object.entries(LABELS)) {
  const node = el(id);
  const label = node.querySelectorAll?.(".label")[0];
  (label || node).textContent = t(word);
}
for (const tab of document.querySelectorAll(".tab")) {
  tab.textContent = t(tab.textContent);
}
for (const scope of document.querySelectorAll(".scope")) {
  scope.textContent = t(scope.textContent);
}
el("review-send").textContent = t("Send as a message");
// And what a control is called where it shows no word: its hint, and its name to a screen reader.
for (const tag of ["input", "textarea", "button", "div", "nav", "section"]) {
  for (const node of document.querySelectorAll(tag)) {
    for (const name of ["placeholder", "title", "aria-label"]) {
      const word = node.getAttribute?.(name);
      if (word && SAID[word]) node.setAttribute(name, SAID[word]);
    }
  }
}

// The sidebar's pages, each known by a picture as well as its word, drawn after
// the words, which are written over whatever a row holds where it has no label of its own.
el("assistant-btn").prepend(brainPortrait("brain-nav"));
const brainNotificationCount = text("span", "brain-notification-count");
brainNotificationCount.hidden = true;
el("assistant-btn").append(brainNotificationCount);
el("thread-head").prepend(brainPortrait("brain-header-face"));
for (const [id, icon] of Object.entries({
  "office-btn": "building",
  activity: "activity",
  "mobile-btn": "phone",
  "new-thread": "square-pen",
  "settings-btn": "settings",
})) {
  el(id).prepend(drawn(icon, "icon nav-icon"));
}

for (const button of document.querySelectorAll(".by")) {
  button.textContent = t(button.textContent);
}
for (const [id, word] of [
  ["message", "Message…"],
  ["member-reply", "Reply in thread…"],
  ["say", "Message the team…"],
  ["tree-search", "Search files…"],
]) {
  el(id).setAttribute("placeholder", t(word));
}

// Which computer this window shows, beside the name at the top of the sidebar: there once
// another one has been added, and in every window of another one.
async function drawComputers() {
  const known = (await native("peers", {}).catch(() => null)) || [];
  knowMachines(known);
  el("computer")?.remove?.();
  if (!PEER && !known.length) return;
  const pick = text("button", null);
  pick.id = "computer";
  pick.type = "button";
  pick.setAttribute("aria-haspopup", "menu");
  pick.title = t("Choose the computer to look at");
  pick.append(text("span", "computer-name", PEER ? PEER.name : t("This computer")), drawn("chevron-down"));
  pick.addEventListener("click", async (event) => {
    event.stopPropagation?.();
    if (!el("context-menu").hidden) return closeMenu();
    const { left = 0, bottom = 0 } = pick.getBoundingClientRect?.() || {};
    // Read again: a computer may have been added or removed in another window.
    const now = (await native("peers", {}).catch(() => null)) || [];
    const go = (key) => () => native("peer_open", { key }).catch((error) => report(peerSaid(error)));
    openMenu({ clientX: left, clientY: bottom + 4 }, [
      { key: "here", label: "This computer", icon: "square", on: !PEER, run: go(null) },
      ...now.map((peer) => ({
        key: `peer-${peer.key}`, label: peer.name, icon: "square", on: PEER?.key === peer.key, run: go(peer.key),
      })),
    ]);
  });
  el("brand").append(pick);
}

if (PEER) {
  el("app").dataset.peer = "true";
  for (const id of ["settings-btn", "add-project", "mobile-btn"]) el(id).hidden = true;
}

applyTheme();
enterOffice();
const firstRead = refresh(true);
if (PEER) {
  // A room chosen in the other window's office, before this one was open and after.
  if (PEER.thread) firstRead.then(() => answerAt(PEER.thread));
  window.__TAURI__?.event?.listen?.("orochi-open-thread", ({ payload }) => void answerAt(payload), { target: `peer-${PEER.key}` });
}
drawComputers();
checkUpdate();
