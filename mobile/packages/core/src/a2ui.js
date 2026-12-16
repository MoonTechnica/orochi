// A2UI v1.0 as Orochi's two clients read it: what a surface's values resolve to, the catalog's
// functions, template children, checks, and the message a press sends. The window loads this
// file as a script and the phone imports it; `desktop/src/a2ui.js` and
// `mobile/packages/core/src/a2ui.js` are one file kept identical by a test, so the two cannot
// read the same surface differently. It draws nothing: `view` returns a plain tree each client
// draws with components of its own.
(function (root) {
  'use strict';

  const VERSION = '1.0';
  const BASIC = 'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json';
  const OROCHI = 'https://orochi.dev/a2ui/catalogs/chat/v1/catalog.json';
  // Where an input that is bound to nothing keeps what was entered. Never sent to the agent.
  const LOCAL = '__local__';
  const DEPTH = 12;

  function parts(path) {
    return String(path)
      .split('/')
      .slice(1)
      .map((part) => part.replace(/~1/g, '/').replace(/~0/g, '~'));
  }

  function get(data, path) {
    let at = data;
    for (const part of parts(path)) {
      if (at === null || at === undefined || typeof at !== 'object') return undefined;
      at = at[part];
    }
    return at;
  }

  /** The model with `value` at `path`; nothing it shares with the old one is changed. */
  function set(data, path, value) {
    const put = (at, keys) => {
      if (!keys.length) return value;
      const [key, ...rest] = keys;
      const copy = Array.isArray(at)
        ? at.slice()
        : at !== null && typeof at === 'object'
          ? { ...at }
          : {};
      copy[key] = put(copy[key], rest);
      return copy;
    };
    return put(data, parts(path));
  }

  /** A path as written inside a scope: absolute as it is, anything else under the scope. */
  function join(scope, path) {
    const text = String(path === undefined || path === null ? '' : path);
    if (text.startsWith('/')) return text;
    return text ? `${scope || ''}/${text}` : scope || '';
  }

  function shown(value) {
    if (value === null || value === undefined) return '';
    if (typeof value === 'object') {
      return 'valid' in value ? String(!!value.valid) : JSON.stringify(value);
    }
    return String(value);
  }

  function truthy(value) {
    return value !== null && typeof value === 'object' && 'valid' in value
      ? !!value.valid
      : !!value;
  }

  /** A literal, a `{"@path"}` binding or a `{"@call"}`, as the value it stands for now. */
  function evaluate(value, ctx, depth = 0) {
    if (value === null || value === undefined) return undefined;
    if (typeof value !== 'object') return value;
    if (Array.isArray(value)) return value.map((one) => evaluate(one, ctx, depth + 1));
    if (typeof value['@path'] === 'string') return get(ctx.data, join(ctx.scope, value['@path']));
    if (typeof value['@call'] === 'string') {
      return depth > DEPTH ? undefined : call(value['@call'], value.args || {}, ctx, depth + 1);
    }
    return value;
  }

  const pass = { valid: true };
  const fail = (ctx, key) => ({ valid: false, message: ctx.t ? ctx.t(key) : key });

  function formatted(ctx, number, options) {
    if (!Number.isFinite(number)) return '';
    try {
      return new Intl.NumberFormat(ctx.locale, options).format(number);
    } catch {
      return String(number);
    }
  }

  function digits(decimals, grouping) {
    const options = { useGrouping: grouping !== false };
    if (Number.isFinite(decimals) && decimals >= 0) {
      options.minimumFractionDigits = Math.min(20, Math.floor(decimals));
      options.maximumFractionDigits = Math.min(20, Math.floor(decimals));
    }
    return options;
  }

  /** A Unicode TR35 pattern over the tokens the basic catalog lists, in local time. */
  function formatDate(value, pattern, locale) {
    const date = new Date(typeof value === 'number' ? value : String(value ?? ''));
    if (Number.isNaN(date.getTime())) return '';
    const pad = (number) => String(number).padStart(2, '0');
    const name = (options) => {
      try {
        return new Intl.DateTimeFormat(locale, options).format(date);
      } catch {
        return '';
      }
    };
    const hours = date.getHours();
    const tokens = {
      yyyy: String(date.getFullYear()),
      yy: pad(date.getFullYear() % 100),
      MMMM: name({ month: 'long' }),
      MMM: name({ month: 'short' }),
      MM: pad(date.getMonth() + 1),
      M: String(date.getMonth() + 1),
      dd: pad(date.getDate()),
      d: String(date.getDate()),
      EEEE: name({ weekday: 'long' }),
      EEE: name({ weekday: 'short' }),
      EE: name({ weekday: 'short' }),
      E: name({ weekday: 'short' }),
      HH: pad(hours),
      H: String(hours),
      hh: pad(hours % 12 || 12),
      h: String(hours % 12 || 12),
      mm: pad(date.getMinutes()),
      m: String(date.getMinutes()),
      ss: pad(date.getSeconds()),
      s: String(date.getSeconds()),
      a: hours < 12 ? 'AM' : 'PM',
    };
    return String(pattern).replace(
      /'([^']*)'|yyyy|yy|MMMM|MMM|MM|M|dd|d|EEEE|EEE|EE|E|HH|H|hh|h|mm|m|ss|s|a/g,
      (token, quoted) => (quoted === undefined ? tokens[token] : quoted || "'"),
    );
  }

  function call(name, args, ctx, depth) {
    const arg = (key) => evaluate(args[key], ctx, depth);
    switch (name) {
      case '@index':
        return (ctx.index || 0) + (Number(arg('offset')) || 0);
      case 'required': {
        const value = arg('value');
        const empty =
          value === null ||
          value === undefined ||
          (typeof value === 'string' && !value.trim()) ||
          (Array.isArray(value) && !value.length);
        return empty ? fail(ctx, 'Required') : pass;
      }
      case 'regex': {
        const value = String(arg('value') ?? '');
        const pattern = String(args.pattern ?? '');
        // The pattern is the agent's: bounded here as well as where it was checked.
        if (pattern.length > 256 || value.length > 2000) return fail(ctx, 'Does not match');
        try {
          return new RegExp(pattern, 'u').test(value) ? pass : fail(ctx, 'Does not match');
        } catch {
          return fail(ctx, 'Does not match');
        }
      }
      case 'length': {
        const value = arg('value');
        const length =
          typeof value === 'string' ? [...value].length : Array.isArray(value) ? value.length : 0;
        if (typeof args.min === 'number' && length < args.min) return fail(ctx, 'Too short');
        if (typeof args.max === 'number' && length > args.max) return fail(ctx, 'Too long');
        return pass;
      }
      case 'numeric': {
        const raw = arg('value');
        const value = typeof raw === 'number' ? raw : raw === '' ? NaN : Number(raw);
        if (!Number.isFinite(value)) return fail(ctx, 'Not a number');
        if (typeof args.min === 'number' && value < args.min) return fail(ctx, 'Too small');
        if (typeof args.max === 'number' && value > args.max) return fail(ctx, 'Too large');
        return pass;
      }
      case 'email':
        return /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(String(arg('value') ?? ''))
          ? pass
          : fail(ctx, 'Not an email address');
      case 'formatString':
        return interpolate(String(arg('value') ?? ''), ctx, depth);
      case 'formatNumber':
        return formatted(
          ctx,
          Number(arg('value')),
          digits(Number(arg('decimals')), arg('grouping')),
        );
      case 'formatCurrency':
        return formatted(ctx, Number(arg('value')), {
          ...digits(Number(arg('decimals')), arg('grouping')),
          style: 'currency',
          currency: String(arg('currency') || 'USD'),
        });
      case 'formatDate':
        return formatDate(arg('value'), String(arg('format') ?? ''), ctx.locale);
      case 'pluralize': {
        const value = Number(arg('value'));
        const said = (key) => (args[key] === undefined ? undefined : arg(key));
        const exact = { 0: 'zero', 1: 'one', 2: 'two' }[value];
        if (exact && said(exact) !== undefined) return shown(said(exact));
        let category = 'other';
        try {
          category = new Intl.PluralRules(ctx.locale).select(value);
        } catch {
          // An unknown locale reads as `other`.
        }
        const words = said(category);
        return shown(words === undefined ? said('other') : words);
      }
      case 'and':
        return (Array.isArray(args.values) ? args.values : []).every((one) =>
          truthy(evaluate(one, ctx, depth)),
        );
      case 'or':
        return (Array.isArray(args.values) ? args.values : []).some((one) =>
          truthy(evaluate(one, ctx, depth)),
        );
      case 'not':
        return !truthy(arg('value'));
      default:
        return undefined;
    }
  }

  /** The `}` that closes an expression opened before `from`, past nested ones and quotes. */
  function closing(text, from) {
    let open = 1;
    let quote = null;
    for (let i = from; i < text.length; i += 1) {
      const c = text[i];
      if (quote) {
        if (c === '\\') i += 1;
        else if (c === quote) quote = null;
      } else if (c === "'" || c === '"') quote = c;
      else if (c === '$' && text[i + 1] === '{') {
        open += 1;
        i += 1;
      } else if (c === '}') {
        open -= 1;
        if (!open) return i;
      }
    }
    return -1;
  }

  function interpolate(text, ctx, depth) {
    let out = '';
    let i = 0;
    while (i < text.length) {
      if (text[i] === '\\' && text.startsWith('${', i + 1)) {
        out += '${';
        i += 3;
      } else if (text.startsWith('${', i)) {
        const end = closing(text, i + 2);
        if (end < 0) return out + text.slice(i);
        out += shown(expression(text.slice(i + 2, end), ctx, depth + 1));
        i = end + 1;
      } else {
        out += text[i];
        i += 1;
      }
    }
    return out;
  }

  /** The pieces of a named-argument list, split at the commas that are not inside anything. */
  function pieces(source) {
    const out = [];
    let from = 0;
    let round = 0;
    let quote = null;
    for (let i = 0; i < source.length; i += 1) {
      const c = source[i];
      if (quote) {
        if (c === '\\') i += 1;
        else if (c === quote) quote = null;
      } else if (c === "'" || c === '"') quote = c;
      else if (c === '$' && source[i + 1] === '{') {
        const end = closing(source, i + 2);
        if (end < 0) break;
        i = end;
      } else if (c === '(') round += 1;
      else if (c === ')') round -= 1;
      else if (c === ',' && !round) {
        out.push(source.slice(from, i));
        from = i + 1;
      }
    }
    out.push(source.slice(from));
    return out.map((piece) => piece.trim()).filter(Boolean);
  }

  function written(source, ctx, depth) {
    const text = source.trim();
    if (text.startsWith('${') && closing(text, 2) === text.length - 1) {
      return expression(text.slice(2, -1), ctx, depth + 1);
    }
    const quote = text[0];
    if ((quote === "'" || quote === '"') && text.length > 1 && text.endsWith(quote)) {
      return text.slice(1, -1).replace(/\\(.)/g, '$1');
    }
    if (text === 'true') return true;
    if (text === 'false') return false;
    if (text === 'null') return undefined;
    if (/^-?\d+(\.\d+)?$/.test(text)) return Number(text);
    return expression(text, ctx, depth + 1);
  }

  /** What stands between `${` and `}`: a path into the model, or a function with named arguments. */
  function expression(source, ctx, depth) {
    if (depth > DEPTH) return undefined;
    const text = source.trim();
    const named = /^(@?[A-Za-z_][A-Za-z0-9_]*)\s*\(([\s\S]*)\)$/.exec(text);
    if (!named) return get(ctx.data, join(ctx.scope, text));
    const args = {};
    for (const piece of pieces(named[2])) {
      const colon = piece.indexOf(':');
      if (colon > 0)
        args[piece.slice(0, colon).trim()] = written(piece.slice(colon + 1), ctx, depth);
    }
    return call(named[1], args, ctx, depth + 1);
  }

  /** What each failing check of a component says. */
  function failures(rules, ctx) {
    const out = [];
    for (const rule of Array.isArray(rules) ? rules : []) {
      const result = evaluate(rule.condition, ctx);
      if (truthy(result)) continue;
      const own = result !== null && typeof result === 'object' ? result.message : undefined;
      out.push(rule.message || own || (ctx.t ? ctx.t('Not valid') : 'Not valid'));
    }
    return out;
  }

  const INPUTS = ['TextField', 'CheckBox', 'ChoicePicker', 'Slider', 'DateTimeInput'];
  const HOLDERS = ['Image', 'Video', 'AudioPlayer'];

  /**
   * The surface as a tree of plain values over the model as it is now: templates expanded,
   * every binding and function resolved, each input knowing the path it writes. `surface` is
   * what Orochi stored (`surfaceId`, `components`, `dataModel`), `data` the model in hand.
   */
  function view(surface, data, options = {}) {
    const byId = new Map();
    for (const one of Array.isArray(surface.components) ? surface.components : []) {
      if (one && typeof one.id === 'string') byId.set(one.id, one);
    }
    const node = (id, scope, index, suffix, trail) => {
      const asked = byId.get(id);
      // An id met again on the way down is a cycle; Orochi refuses those, and a renderer
      // that trusted it would hang on the one it missed.
      if (!asked || trail.length > 24 || trail.includes(id)) return null;
      const ctx = { data, scope, index, locale: options.locale, t: options.t };
      const value = (one) => evaluate(one, ctx);
      const text = (one) => shown(value(one));
      const below = [...trail, id];
      const child = (name) =>
        typeof name === 'string' ? node(name, scope, index, suffix, below) : null;
      const children = (list) => {
        if (Array.isArray(list)) return list.map(child).filter(Boolean);
        if (list === null || typeof list !== 'object' || typeof list.componentId !== 'string') {
          return [];
        }
        const at = join(scope, list.path);
        const items = get(data, at);
        return (Array.isArray(items) ? items : [])
          .slice(0, 200)
          .map((_, position) =>
            node(list.componentId, `${at}/${position}`, position, `${suffix}:${position}`, below),
          )
          .filter(Boolean);
      };
      const out = { id, key: id + suffix, component: asked.component };
      if (typeof asked.weight === 'number') out.weight = asked.weight;
      const access = asked['@accessibility'];
      if (access && access.label !== undefined) out.accessibilityLabel = text(access.label);
      if (INPUTS.includes(asked.component)) {
        const bound = asked.value && typeof asked.value['@path'] === 'string';
        out.path = bound ? join(scope, asked.value['@path']) : `/${LOCAL}/${out.key}`;
        const entered = bound ? undefined : get(data, out.path);
        out.value = entered === undefined ? value(asked.value) : entered;
        out.label = text(asked.label);
        out.errors = failures(asked['@checks'], ctx);
      }
      if (HOLDERS.includes(asked.component)) {
        const source = value(asked.url);
        // Only a file Orochi kept is ever loaded; an address is not, whoever wrote it.
        out.media = source !== null && typeof source === 'object' ? source.media || null : null;
        out.description = text(asked.description);
      }
      switch (asked.component) {
        case 'Text':
          out.text = text(asked.text);
          out.variant = asked.variant || 'body';
          break;
        case 'Image':
          out.fit = asked.fit || 'fill';
          out.variant = asked.variant || 'mediumFeature';
          break;
        case 'Video':
        case 'AudioPlayer':
          break;
        case 'Icon': {
          const name = value(asked.name);
          if (name !== null && typeof name === 'object') out.svgPath = text(name.svgPath);
          else out.name = shown(name);
          break;
        }
        case 'Row':
        case 'Column':
          out.children = children(asked.children);
          out.justify = asked.justify || 'start';
          out.align = asked.align || 'stretch';
          break;
        case 'List':
          out.children = children(asked.children);
          out.direction = asked.direction || 'vertical';
          out.align = asked.align || 'stretch';
          break;
        case 'Card':
          out.children = [child(asked.child)].filter(Boolean);
          break;
        case 'Tabs':
          out.tabs = (Array.isArray(asked.tabs) ? asked.tabs : [])
            .map((tab) => ({ title: text(tab.title), child: child(tab.child) }))
            .filter((tab) => tab.child);
          break;
        case 'Modal':
          out.trigger = child(asked.trigger);
          out.content = child(asked.content);
          break;
        case 'Divider':
          out.axis = asked.axis || 'horizontal';
          break;
        case 'Button': {
          const inside = child(asked.child);
          out.children = [inside].filter(Boolean);
          out.variant = asked.variant || 'default';
          out.action = asked.action || {};
          out.scope = scope;
          out.index = index;
          out.label = inside ? words(inside) : '';
          out.errors = failures(asked['@checks'], ctx);
          break;
        }
        case 'TextField':
          out.value = shown(out.value);
          out.placeholder = text(asked.placeholder);
          out.variant = asked.variant || 'shortText';
          break;
        case 'CheckBox':
          out.value = out.value === true;
          break;
        case 'ChoicePicker':
          out.value = Array.isArray(out.value)
            ? out.value.map(String)
            : out.value === null || out.value === undefined || out.value === ''
              ? []
              : [String(out.value)];
          out.variant = asked.variant || 'mutuallyExclusive';
          out.displayStyle = asked.displayStyle || 'checkbox';
          out.filterable = asked.filterable === true;
          out.options = (Array.isArray(asked.options) ? asked.options : []).map((option) => ({
            label: text(option.label),
            value: String(option.value),
          }));
          break;
        case 'Slider': {
          out.min = typeof asked.min === 'number' ? asked.min : 0;
          out.max = typeof asked.max === 'number' ? asked.max : 100;
          const number = Number(out.value);
          out.value = Number.isFinite(number)
            ? Math.min(out.max, Math.max(out.min, number))
            : out.min;
          if (typeof asked.steps === 'number' && asked.steps > 0) out.steps = asked.steps;
          break;
        }
        case 'DateTimeInput':
          out.value = shown(out.value);
          out.enableDate = asked.enableDate === true;
          out.enableTime = asked.enableTime === true;
          out.min = text(asked.min);
          out.max = text(asked.max);
          break;
        case 'Code':
          out.text = text(asked.text);
          out.language = typeof asked.language === 'string' ? asked.language : '';
          break;
        case 'Badge':
          out.text = text(asked.text);
          out.tone = asked.tone || 'neutral';
          break;
        case 'Stat':
          out.label = text(asked.label);
          out.value = text(asked.value);
          out.tone = asked.tone || 'neutral';
          break;
        case 'Progress': {
          const number = Number(value(asked.value));
          out.value = Number.isFinite(number) ? Math.min(1, Math.max(0, number)) : 0;
          out.label = text(asked.label);
          break;
        }
        case 'Steps': {
          const items = value(asked.items);
          out.items = (Array.isArray(items) ? items : []).map((item) => ({
            text: text(item && item.text),
            state: ['done', 'active', 'failed'].includes(item && item.state) ? item.state : 'todo',
          }));
          break;
        }
        case 'Table': {
          const rows = value(asked.rows);
          out.columns = (Array.isArray(asked.columns) ? asked.columns : []).map(text);
          out.rows = (Array.isArray(rows) ? rows : [])
            .slice(0, 200)
            .map((row) => (Array.isArray(row) ? row : []).map(text));
          break;
        }
        default:
          // A component a newer Orochi checked and this client does not know: its words.
          out.text = text(asked.text);
          break;
      }
      return out;
    };
    return node('root', '', 0, '', []);
  }

  /** Every node under one, itself first. */
  function walk(node, visit) {
    if (!node) return;
    visit(node);
    for (const child of node.children || []) walk(child, visit);
    for (const tab of node.tabs || []) walk(tab.child, visit);
    walk(node.trigger, visit);
    walk(node.content, visit);
  }

  /** What a part of the tree says, as one line: a button's words, a tab's name. */
  function words(node) {
    const out = [];
    walk(node, (one) => {
      const said = one.component === 'Stat' ? `${one.label} ${one.value}` : one.text || '';
      if (said.trim()) out.push(said.trim());
    });
    return out.join(' ');
  }

  /** What the person entered, one line an input, as their message shows it. */
  function answers(tree, options = {}) {
    const out = [];
    walk(tree, (node) => {
      if (!INPUTS.includes(node.component)) return;
      let said = node.value;
      if (node.component === 'CheckBox') {
        said = options.t ? options.t(node.value ? 'yes' : 'no') : node.value ? 'yes' : 'no';
      } else if (node.component === 'ChoicePicker') {
        said = node.value
          .map((one) => (node.options.find((option) => option.value === one) || {}).label || one)
          .join(', ');
      } else if (node.component === 'TextField' && node.variant === 'obscured') {
        said = node.value ? '••••' : '';
      }
      const text = shown(said).trim();
      if (text) out.push(`- ${node.label || node.path.split('/').pop()}: ${text}`);
    });
    return out;
  }

  /** The model as the agent may be sent it: without what unbound inputs hold. */
  function model(data) {
    if (data === null || typeof data !== 'object' || Array.isArray(data)) return {};
    const { [LOCAL]: _local, ...rest } = data;
    return rest;
  }

  /**
   * What pressing a button does: `{ open }` for the one local function a surface may call, or
   * `{ event, metadata, words }`: the A2UI action message for the agent, the model beside it
   * where the surface asked for one, and the words that stand for it in the person's message.
   */
  function press(surface, data, node, options = {}) {
    const ctx = {
      data,
      scope: node.scope,
      index: node.index,
      locale: options.locale,
      t: options.t,
    };
    const action = node.action || {};
    if (action.functionCall) {
      const asked = action.functionCall;
      if (asked['@call'] !== 'openUrl') return {};
      return { open: shown(evaluate((asked.args || {}).url, ctx)) };
    }
    if (!action.event || typeof action.event.name !== 'string') return {};
    const context = {};
    for (const [key, one] of Object.entries(action.event.context || {})) {
      const resolved = evaluate(one, ctx);
      context[key] = resolved === undefined ? null : resolved;
    }
    const event = {
      version: VERSION,
      action: {
        name: action.event.name,
        surfaceId: surface.surfaceId,
        sourceComponentId: node.id,
        timestamp: (options.now || new Date()).toISOString(),
        context,
      },
    };
    const said = shown(evaluate(action.event.userMessage, ctx)).trim();
    if (said) event.action.userMessage = said;
    const metadata =
      surface.sendDataModel === true
        ? {
            a2uiRendererDataModel: {
              version: VERSION,
              surfaces: { [surface.surfaceId]: model(data) },
            },
          }
        : null;
    return { event, metadata, words: said || node.label };
  }

  const FENCE = '```a2ui';

  /**
   * The person's message for a press, which is how an action reaches an agent here: the words,
   * what they entered, then a fenced block holding the action message and, on a second line,
   * the transport metadata (the model, where the surface asked for it).
   */
  function compose(said, lines, event, metadata) {
    const head = [said, ...lines].filter((line) => line && line.trim()).join('\n');
    const body = [event, metadata].filter(Boolean).map((one) => JSON.stringify(one));
    return `${head}\n\n${FENCE}\n${body.join('\n')}\n\`\`\``;
  }

  /** A message as the person reads it: without the action message a press put under it. */
  function spoken(text) {
    const source = String(text ?? '');
    const at = source.lastIndexOf(`\n${FENCE}\n`);
    if (at < 0 || !source.trimEnd().endsWith('```')) return source;
    return source.slice(0, at).trimEnd();
  }

  /** A conversation or a project in the app: the only address a surface opens. */
  function place(target) {
    const found = /^orochi:\/\/(thread|project)\/([A-Za-z0-9_-]{1,80})$/.exec(String(target ?? ''));
    return found ? { kind: found[1], id: found[2] } : null;
  }

  root.A2UI = {
    VERSION,
    BASIC,
    OROCHI,
    LOCAL,
    get,
    set,
    join,
    evaluate,
    view,
    walk,
    words,
    answers,
    model,
    press,
    compose,
    spoken,
    place,
  };
})(globalThis);
