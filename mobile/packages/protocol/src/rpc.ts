import type {
  ArtifactDocument,
  ArtifactDraft,
  ArtifactSummary,
  AgentRow,
  Browse,
  ConversationUpdate,
  EarlierTurns,
  Folder,
  GitHubAccountTemplates,
  GitHubTemplate,
  Placement,
  SandboxStatus,
  BoardIssues,
  ProjectAdded,
  ItemFull,
  LiveSeat,
  LiveTask,
  Member,
  Mention,
  ProjectRow,
  Prompt,
  RouteStats,
  Said,
  SearchHit,
  Talk,
  Team,
  WorkPage,
  WorkSection,
  ThreadBoard,
  Thread,
  FileText,
  TreeEntry,
  TreeHit,
  GitOverview,
  BoardPart,
  FileRow,
  DiffScope,
  KeeperState,
  NoticeRow,
  ResidentRow,
  RoutineRow,
} from './types';
import type { RemoteClient } from './client';

/** Typed wrappers over the whitelisted `/rpc/<command>` surface the app uses. */
export const api = (c: RemoteClient) => ({
  sidebar: (archived = false, limit = 200) => c.rpc<ProjectRow[]>('sidebar', { limit, archived }),
  thread: (id: string) => c.rpc<Thread | null>('thread', { id }),
  /** The conversation as a phone draws it; with `have`, only what changed since that version. */
  conversation: (id: string, have?: string) =>
    c.rpc<ConversationUpdate | null>('conversation', have ? { id, have } : { id }),
  /** The turns before turn `before` of a conversation that was given at its newest turns. */
  earlier: (id: string, before: number, beforeSeq?: number | null) =>
    c.rpc<EarlierTurns | null>(
      'conversation',
      beforeSeq == null ? { id, before } : { id, before, before_seq: beforeSeq },
    ),
  item: (thread: string, seq: number) => c.rpc<ItemFull | null>('item', { thread, seq }),
  patch: (id: number) => c.rpc<string | null>('patch', { id }),
  room: (thread: string) => c.rpc<Said[]>('room', { thread }),
  chatter: (since: number) => c.rpc<Talk[]>('chatter', { since }),
  members: (thread: string) => c.rpc<Member[]>('members', { thread }),
  renameMember: (thread: string, member: string, name: string) =>
    c.rpc<null>('rename_member', { thread, member, name }),
  mentions: () => c.rpc<Mention[]>('mentions'),
  team: (thread: string, section?: 'board') =>
    c.rpc<Team>('team', section ? { thread, section } : { thread }),
  workPage: (thread: string, section: WorkSection, page: number) =>
    c.rpc<WorkPage | Team>('team', { thread, section, page }),
  /** What is open in every conversation of the desktop. One older than this answers an error. */
  boards: () => c.rpc<ThreadBoard[]>('boards'),
  openPrompts: () => c.rpc<Prompt[]>('open_prompts'),
  liveSeats: () => c.rpc<LiveSeat[]>('live_seats'),
  liveTasks: () => c.rpc<LiveTask[]>('live_tasks'),
  search: (query: string) => c.rpc<SearchHit[]>('search', { query }),
  agents: () => c.rpc<AgentRow[]>('agents'),
  insights: () => c.rpc<RouteStats[]>('insights'),
  residents: () => c.rpc<ResidentRow[]>('residents'),
  routines: () => c.rpc<RoutineRow[]>('routines'),
  notices: (unread = false) => c.rpc<NoticeRow[]>('notices', { unread }),
  keeper: () => c.rpc<KeeperState>('keeper'),
  /**
   * A phone can run, pause or resume a routine, and allow or decline one an agent proposed;
   * deleting one stays at the desktop.
   */
  routineAction: (id: string, action: 'run' | 'pause' | 'resume' | 'approve' | 'decline') =>
    c.rpc<boolean>('routine_action', { id, action }),
  /** Makes a resident: a pinned conversation with a folder of its own, to talk to. */
  residentAdd: (name: string, instruction: string, language?: string) =>
    c.rpc<{ thread: string; home: string }>('resident_add', { name, instruction, language }),
  /** Pauses or resumes a resident: the one switch for everything it has scheduled. */
  residentAction: (name: string, action: 'pause' | 'resume') =>
    c.rpc<boolean>('resident_action', { name, action }),
  /** What every agent in every project is told holds for all the person's work. */
  residentPolicy: () => c.rpc<{ policy: string }>('resident_policy'),
  /** Saves it; the lines Orochi left out (a step that must not be taken) come back. */
  saveResidentPolicy: (name: string, policy: string) =>
    c.rpc<{ policy: string; left_out: string[] }>('save_resident_policy', { name, policy }),
  readNotices: (id?: number) => c.rpc<null>('read_notices', id === undefined ? {} : { id }),
  /** Provider -> small PNG data URL of the vendor's icon, where its app is installed on the desktop. */
  agentIcons: () => c.rpc<Record<string, string>>('agent_icons'),
  folders: () => c.rpc<Folder[]>('folders'),
  treeRead: (thread: string, path: string) => c.rpc<FileText>('tree_read', { thread, path }),
  treePatch: (thread: string, scope: string, path: string) =>
    c.rpc<string>('tree_patch', { thread, scope, path }),
  treeList: (thread: string, dir: string) => c.rpc<TreeEntry[]>('tree_list', { thread, dir }),
  treeFind: (thread: string, query: string, by: 'name' | 'content', limit = 50) =>
    c.rpc<TreeHit[] | null>('tree_find', { thread, query, by, limit }),
  treeFiles: (thread: string, scope: DiffScope) =>
    c.rpc<FileRow[]>('tree_files', { thread, scope }),
  gitOverview: (thread: string) => c.rpc<GitOverview>('git_overview', { thread }),
  gitShow: (thread: string, hash: string) => c.rpc<string>('git_show', { thread, hash }),
  board: (thread: string) => c.rpc<BoardPart[]>('board', { thread }),
  artifacts: (thread: string) =>
    c.rpc<ArtifactSummary[]>('artifact', { thread, request: { action: 'list' } }),
  artifact: (thread: string, id: string) =>
    c.rpc<ArtifactDocument>('artifact', { thread, request: { action: 'read', id } }),
  saveArtifact: (
    thread: string,
    draft: ArtifactDraft,
    document?: Pick<ArtifactSummary, 'id' | 'revision'>,
  ) =>
    c.rpc<{ id: string }>('artifact', {
      thread,
      request: document
        ? { action: 'update', ...document, ...draft }
        : { action: 'create', ...draft },
    }),
  shareArtifact: (
    thread: string,
    id: string,
    revision: number,
    project: string,
    enabled: boolean,
  ) =>
    c.rpc<{ id: string }>('artifact', {
      thread,
      request: { action: 'share', id, revision, project, enabled },
    }),
  deleteArtifact: (thread: string, id: string, revision: number) =>
    c.rpc<null>('artifact', { thread, request: { action: 'delete', id, revision } }),
  /** The person's own tasks on the board; an agent's ticket is the agent's to move. */
  taskAdd: (thread: string, title: string) => c.rpc<number>('task_add', { thread, title }),
  taskSet: (thread: string, n: number, change: { title?: string; status?: string }) =>
    c.rpc<null>('task_set', { thread, n, ...change }),
  taskDelete: (thread: string, n: number) => c.rpc<null>('task_delete', { thread, n }),
  /** Hands a task to the team as the person's message, and starts a host for it. */
  taskAsk: async (thread: string, n: number, text: string) => {
    const turn = await c.rpc<string>('task_ask', { thread, n, text });
    await c.rpc<boolean>('ensure_host', { thread }).catch(() => {});
    return turn;
  },
  comment: (thread: string, comments: [string, number, string][]) =>
    c.rpc<string>('comment', { thread, comments }),
  /** `files` are paths `keepUpload` returned for this conversation; nothing else is accepted. */
  send: (thread: string, text: string, files: string[] = []) =>
    c.rpc<string>('send', files.length ? { thread, text, files } : { thread, text }),
  reply: (thread: string, root: string, text: string) =>
    c.rpc<null>('reply', { thread, root, text }),
  say: (
    thread: string,
    text: string,
    to: string | null = null,
    member: string | null = null,
    files: string[] = [],
    alsoChannel = false,
  ) =>
    c.rpc<null>('say', {
      thread,
      to,
      text,
      member,
      ...(files.length ? { files } : {}),
      ...(alsoChannel ? { also_channel: true } : {}),
    }),
  /** Sends a file's bytes to the desktop, which keeps it beside the conversation; its path there. */
  keepUpload: (thread: string, name: string, data: string) =>
    c.rpc<string>('keep_upload', { thread, name, data }, 120_000),
  /** The pages agents' browsers are on (the window's Agents' browser tab). Looking only. */
  agentPages: (thread?: string) => c.rpc<AgentPages>('agent_pages', thread ? { thread } : {}),
  agentFrame: (
    agent: string,
    since: number | null,
    width: number,
    height: number,
    /** The page takes this size while it is looked at here: the page itself, not a thumbnail. */
    fit = false,
  ) => c.rpc<AgentFrame>('agent_frame', { agent, since, width, height, fit }, 30_000),
  /** What the person does in the page an agent of this conversation has open. */
  agentAct: (
    thread: string,
    agent: string,
    tool: OwnTabTool | 'view_handoff_done',
    args: Record<string, unknown> = {},
  ) => c.rpc<{ left?: boolean }>('agent_act', { thread, agent, tool, args }, 30_000),
  agentUnwatch: (agent: string) => c.rpc<unknown>('agent_unwatch', { agent }),
  /** The person's own browser tab for this conversation, on the desktop: one `view_*` call of
   *  it (open, navigate, back, forward, reload, resize, frame, input, dialog, unwatch, close). */
  browser: (
    thread: string,
    tool: OwnTabTool,
    args: Record<string, unknown> = {},
    timeout?: number,
    tab?: string,
  ) =>
    tab && tab !== 'browser'
      ? c.rpc<OwnTab>('browser_tab', { thread, tool, args, tab }, timeout ?? 30_000)
      : c.rpc<OwnTab>('browser', { thread, tool, args }, timeout ?? 30_000),
  /** This Mac's iOS simulators, and a screenshot of a booted one. */
  simulators: (thread?: string) => c.rpc<Simulator[]>('simulators', thread ? { thread } : {}),
  simulatorInput: (thread: string, device: string, input: SimulatorInput) =>
    c.rpc<null>('simulator_input', { thread, device, input }, 30000),
  simulatorFrame: (device: string) =>
    c.rpc<{ image: string }>('simulator_frame', { device }, 30_000),
  answer: async (prompt: string, option: string | null, thread?: string) => {
    const saved = await c.rpc<boolean>('answer', { prompt, option });
    if (saved && thread && (option === 'create' || option === 'brain_apply')) {
      await c.rpc<boolean>('ensure_host', { thread }).catch(() => {});
    }
    return saved;
  },
  interrupt: (thread: string) => c.rpc<null>('interrupt', { thread }),
  /** Stops everyone working on the displayed request. A stale or repeated request returns false. */
  stopRequest: (thread: string, turn: string) => c.rpc<boolean>('stop_request', { thread, turn }),
  /** A stale cancellation returns false. Never turn that into a thread-wide interrupt. */
  cancelWait: (thread: string, since: number) => c.rpc<boolean>('cancel_wait', { thread, since }),
  /** How far the thread takes each request; its host moves there before the next one. */
  setLevel: (thread: string, level: string) => c.rpc<null>('set_level', { thread, level }),
  stopSeat: (thread: string, seat: string | null) => c.rpc<null>('stop_seat', { thread, seat }),
  seen: (thread: string, notifications?: boolean) => c.rpc<null>('seen', { thread, notifications }),
  seeMentions: (thread: string) => c.rpc<null>('see_mentions', { thread }),
  /** A sandbox the folder does not have yet is made at the window, never from here. */
  newThread: (root: string, worktree = false, sandbox: string | null = null) =>
    c.rpc<string>('new_thread', { root, worktree, sandbox }),
  boardIssues: (thread: string, link?: string) =>
    c.rpc<BoardIssues>('board_issues', { thread, link }),
  sandboxStatus: (thread: string) => c.rpc<SandboxStatus | null>('sandbox_status', { thread }),
  placement: (root: string) => c.rpc<Placement>('placement', { root }),
  browse: (path: string | null = null) => c.rpc<Browse>('browse', { path }),
  addProject: (root: string) => c.rpc<ProjectAdded>('add_project', { root }),
  githubAccountTemplates: () =>
    c.rpc<GitHubAccountTemplates>('github_account_templates', {}, 35_000),
  githubTemplates: (query: string) =>
    c.rpc<GitHubTemplate[]>('github_templates', { query }, 45_000),
  cloneProjectTemplate: (template: GitHubTemplate, parent: string, name: string) =>
    c.rpc<ProjectAdded>(
      'clone_project_template',
      { template: template.full_name, private: template.private, parent, name },
      6 * 60 * 1000,
    ),
  /** A clone can take minutes: the desktop stops it after 15, so the wait is a little longer. */
  cloneProject: (url: string, name: string | null = null) =>
    c.rpc<ProjectAdded>('clone_project', { url, name }, 16 * 60 * 1000),
  ensureHost: (thread: string) => c.rpc<boolean>('ensure_host', { thread }),
  renameThread: (thread: string, title: string) => c.rpc<null>('rename_thread', { thread, title }),
  pinThread: (thread: string, pinned: boolean) => c.rpc<null>('pin_thread', { thread, pinned }),
  archiveThread: (thread: string, archived: boolean) =>
    c.rpc<null>('archive_thread', { thread, archived }),
});

export type Api = ReturnType<typeof api>;

export interface AgentPage {
  scope: string;
  label?: string;
  url?: string;
  title?: string;
  favicon?: string | null;
}
export interface AgentPages {
  agents: AgentPage[];
  /** The browser is off in the desktop's settings. */
  off?: boolean;
}
/** An agent's page as it stands: what a tab says, and what the agent asks or is doing. */
export interface AgentFrame extends OwnTab {
  /** The page's own size, which a touch is placed within. */
  page?: { width: number; height: number };
  /** What the agent asks the person to do in it. */
  handoff?: string | null;
  /** The agent is at work in it now. */
  acting?: boolean;
}
export type OwnTabTool =
  | 'view_open'
  | 'view_navigate'
  | 'view_back'
  | 'view_forward'
  | 'view_reload'
  | 'view_resize'
  | 'view_frame'
  | 'view_input'
  | 'view_dialog'
  | 'view_unwatch'
  | 'view_close';
/** What the person's tab says: its newest frame (after `since`) and where it is. */
export interface OwnTab {
  /** The browser is off in the desktop's settings. */
  off?: boolean;
  frame?: { seq: number; jpeg: string; width?: number; height?: number } | null;
  url?: string;
  title?: string;
  back?: boolean;
  forward?: boolean;
  loading?: boolean;
  dialog?: { type: 'alert' | 'confirm' | 'prompt' | string; message: string } | null;
}
export type SimulatorInput =
  | { kind: 'gesture'; from: [number, number]; to: [number, number]; ms: number }
  | { kind: 'text' | 'copy'; text: string }
  | { kind: 'home' | 'release' };

export interface Simulator {
  interactive?: boolean;
  udid: string;
  name: string;
  state: string;
  runtime?: string;
  /** `android` for an Android emulator (its id starts `android:`); an iOS simulator otherwise. */
  platform?: 'ios' | 'android';
  /** The folder of the agent session driving it, while one is. */
  driven_in?: string | null;
}
