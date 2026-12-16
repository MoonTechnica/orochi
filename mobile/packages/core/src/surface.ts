import './a2ui.js';
import type { ItemRow } from '@orochi/protocol';

/**
 * A surface as Orochi stored it (`surface.rs` checked it): A2UI v1.0's flat component list and
 * the data model it was created with. `deleted` is the row a `deleteSurface` leaves.
 */
export interface Surface {
  surfaceId: string;
  catalogId?: string;
  sendDataModel?: boolean;
  components: Array<Record<string, unknown> & { id: string; component: string }>;
  dataModel: Record<string, unknown>;
  deleted?: boolean;
}

/** A kept file an Image, Video or AudioPlayer shows: what a media item carries. */
export interface SurfaceMedia {
  sha: string;
  mime: string;
  name: string;
  kind?: string;
  bytes?: number;
}

export type SurfaceTone = 'neutral' | 'info' | 'success' | 'warning' | 'danger';

/** One node of the resolved tree `view` returns: plain values, ready to draw. */
export interface SurfaceNode {
  id: string;
  key: string;
  component: string;
  weight?: number;
  accessibilityLabel?: string;
  children?: SurfaceNode[];
  tabs?: Array<{ title: string; child: SurfaceNode }>;
  trigger?: SurfaceNode | null;
  content?: SurfaceNode | null;
  text?: string;
  label?: string;
  variant?: string;
  value?: unknown;
  path?: string;
  errors?: string[];
  placeholder?: string;
  options?: Array<{ label: string; value: string }>;
  displayStyle?: string;
  filterable?: boolean;
  min?: number | string;
  max?: number | string;
  steps?: number;
  enableDate?: boolean;
  enableTime?: boolean;
  media?: SurfaceMedia | null;
  description?: string;
  fit?: string;
  name?: string;
  svgPath?: string;
  justify?: string;
  align?: string;
  direction?: string;
  axis?: string;
  language?: string;
  tone?: SurfaceTone;
  items?: Array<{ text: string; state: 'done' | 'active' | 'todo' | 'failed' }>;
  columns?: string[];
  rows?: string[][];
  action?: unknown;
  scope?: string;
  index?: number;
}

export interface SurfaceOptions {
  locale?: string;
  t?: (key: string) => string;
  now?: Date;
}

export interface SurfacePress {
  open?: string;
  event?: Record<string, unknown>;
  metadata?: Record<string, unknown> | null;
  words?: string;
}

interface Runtime {
  VERSION: string;
  BASIC: string;
  OROCHI: string;
  LOCAL: string;
  get(data: unknown, path: string): unknown;
  set<T>(data: T, path: string, value: unknown): T;
  view(surface: Surface, data: unknown, options?: SurfaceOptions): SurfaceNode | null;
  walk(node: SurfaceNode | null, visit: (node: SurfaceNode) => void): void;
  words(node: SurfaceNode): string;
  answers(tree: SurfaceNode | null, options?: SurfaceOptions): string[];
  press(surface: Surface, data: unknown, node: SurfaceNode, options?: SurfaceOptions): SurfacePress;
  compose(
    said: string,
    lines: string[],
    event: Record<string, unknown>,
    metadata?: Record<string, unknown> | null,
  ): string;
  spoken(text: string): string;
  place(target: string): { kind: 'thread' | 'project'; id: string } | null;
}

/** A2UI v1.0 as both clients read it: `a2ui.js`, the same file the window loads. */
export const A2UI = (globalThis as unknown as { A2UI: Runtime }).A2UI;

/** The surface a timeline row carries, or nothing where the row is not one that can be drawn. */
export function surfaceOf(item: Pick<ItemRow, 'kind' | 'data'>): Surface | null {
  if (item.kind !== 'surface') return null;
  const data = item.data as Partial<Surface> | null;
  if (!data || typeof data.surfaceId !== 'string') return null;
  if (data.deleted)
    return { surfaceId: data.surfaceId, components: [], dataModel: {}, deleted: true };
  if (!Array.isArray(data.components)) return null;
  return { ...(data as Surface), dataModel: (data.dataModel as Record<string, unknown>) ?? {} };
}

/** The person's message for a press of `node`, or the place it opens. */
export function surfacePress(
  surface: Surface,
  data: unknown,
  node: SurfaceNode,
  options: SurfaceOptions = {},
): { open: { kind: 'thread' | 'project'; id: string } | null; message: string | null } {
  const pressed = A2UI.press(surface, data, node, options);
  if (pressed.open !== undefined) return { open: A2UI.place(pressed.open), message: null };
  if (!pressed.event) return { open: null, message: null };
  const lines = A2UI.answers(A2UI.view(surface, data, options), options);
  return {
    open: null,
    message: A2UI.compose(pressed.words ?? '', lines, pressed.event, pressed.metadata),
  };
}
