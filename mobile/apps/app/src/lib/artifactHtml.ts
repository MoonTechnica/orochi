import { parseFragment, serialize, type DefaultTreeAdapterTypes } from 'parse5';

const elements = new Set(
  'div section article header footer main aside nav h1 h2 h3 h4 h5 h6 p span pre code blockquote ol ul li b strong i em u s br hr table thead tbody tfoot tr td th caption style details summary small mark sub sup dl dt dd figure figcaption'.split(
    ' ',
  ),
);
const attributes = new Set(['class', 'id', 'style', 'colspan', 'rowspan', 'open']);

function keepStatic(parent: DefaultTreeAdapterTypes.ParentNode, depth = 0) {
  if (depth >= 80) {
    parent.childNodes = [];
    return;
  }
  parent.childNodes = parent.childNodes.filter((node) => {
    if (!('tagName' in node)) return node.nodeName === '#text';
    if (node.namespaceURI !== 'http://www.w3.org/1999/xhtml' || !elements.has(node.tagName))
      return false;
    node.attrs = node.attrs.filter((attr) => !attr.namespace && attributes.has(attr.name));
    keepStatic(node, depth + 1);
    return true;
  });
}

/** Match the desktop's static HTML preview. The caller also disables script execution. */
export function artifactHtml(body: string) {
  const fragment = parseFragment(body);
  keepStatic(fragment);
  return (
    '<!doctype html><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">' +
    "<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'\">" +
    '<style>body{font:15px/1.6 system-ui;padding:12px;overflow-wrap:anywhere}pre{white-space:pre-wrap}</style>' +
    serialize(fragment)
  );
}
