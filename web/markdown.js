// Marked 18.4.1 is used as a lexer only. Never render parser-produced HTML.
// The build serves the pinned browser distribution and its license before this file.
(() => {
  "use strict";
  const lexer = window.marked?.lexer;
  const MAX_DEPTH = 24;
  const MAX_NODES = 4096;

  function destination(href) {
    if (typeof href !== "string" || href.length > 2048 ||
        !/^https?:\/\/[^/?#\\]/i.test(href) ||
        /[\s\\\u0000-\u001f\u007f-\u009f\u202a-\u202e\u2066-\u2069]/u.test(href)) return null;
    try {
      const url = new URL(href);
      if (!["https:", "http:"].includes(url.protocol) ||
          !url.hostname || url.username || url.password) return null;
      return url.href;
    } catch {
      return null;
    }
  }

  // GFM fills missing cells, so even a short message can expand into a large
  // table. Bound the work before tokenization as well as during DOM creation.
  function bounded(source) {
    if (source.length > 16000 || Array.from(source).length > 8000) return false;
    const lines = source.split(/\r\n?|\n/);
    if (lines.length > 1024) return false;
    for (const line of lines) {
      if (line.split("|").length * lines.length > 8192 ||
          line.match(/^[\t >]*/)[0].split(">").length > MAX_DEPTH + 1) return false;
    }
    return true;
  }

  function render(source, appendText) {
    const text = String(source ?? "");
    const output = document.createDocumentFragment();
    const fallback = () => {
      const plain = document.createElement("p");
      plain.textContent = text;
      output.replaceChildren(plain);
      return output;
    };
    if (!text || !lexer || !bounded(text)) return fallback();

    // Do not expose a partially parsed message to a mention collector when
    // a later block exceeds the rendering budget.
    const plainRuns = [];
    let remaining = MAX_NODES;
    function count() {
      if (--remaining < 0) throw new RangeError("Markdown size");
    }
    function child(parent, name) {
      count();
      const el = document.createElement(name);
      parent.append(el);
      return el;
    }

    function walk(parent, tokens, depth, decorate) {
      if (depth > MAX_DEPTH) throw new RangeError("Markdown nesting");
      for (const token of tokens) {
        count();
        const inside = (el, list = token.tokens, processText = decorate) =>
          walk(el, list, depth + 1, processText);
        switch (token.type) {
          case "space":
          case "def":
            break;
          case "text":
            if (token.tokens) inside(parent);
            else {
              const run = document.createTextNode(token.text);
              parent.append(run);
              if (decorate && token.text) plainRuns.push(run);
            }
            break;
          case "escape":
            parent.append(token.text);
            break;
          case "paragraph":
            inside(child(parent, "p"));
            break;
          case "heading":
            inside(child(parent, ["h1", "h2", "h3", "h4", "h5", "h6"][token.depth - 1] || "p"));
            break;
          case "strong":
          case "em":
          case "del":
          case "blockquote":
            inside(child(parent, token.type));
            break;
          case "hr":
          case "br":
            child(parent, token.type);
            break;
          case "list": {
            const list = child(parent, token.ordered ? "ol" : "ul");
            if (token.ordered && Number.isSafeInteger(token.start)) list.start = token.start;
            for (const item of token.items) inside(child(list, "li"), item.tokens);
            break;
          }
          case "checkbox":
            parent.append(token.checked ? "☑ " : "☐ ");
            break;
          case "code": {
            const code = child(child(parent, "pre"), "code");
            const lang = token.lang?.trim().split(/\s+/, 1)[0];
            if (lang && /^[\w+#.-]{1,32}$/.test(lang)) code.dataset.language = lang;
            code.textContent = token.text;
            break;
          }
          case "codespan":
            child(parent, "code").textContent = token.text;
            break;
          case "table": {
            const wrap = child(parent, "div");
            wrap.className = "md-table-wrap";
            const table = child(wrap, "table");
            function row(section, cells, header) {
              const tr = child(section, "tr");
              for (const cell of cells) {
                const td = child(tr, header ? "th" : "td");
                if (header) td.scope = "col";
                if (["left", "right", "center"].includes(cell.align)) td.dataset.align = cell.align;
                inside(td, cell.tokens);
              }
            }
            row(child(table, "thead"), token.header, true);
            const tbody = child(table, "tbody");
            for (const cells of token.rows) row(tbody, cells, false);
            break;
          }
          case "link": {
            const href = destination(token.href);
            if (!href) {
              // A disallowed link is literal content, not a clickable target.
              parent.append(token.raw);
              break;
            }
            const anchor = child(parent, "a");
            anchor.href = href;
            anchor.target = "_blank";
            anchor.rel = "noopener noreferrer";
            anchor.referrerPolicy = "no-referrer";
            anchor.title = href;
            inside(anchor, token.tokens, false);
            if (!anchor.textContent.trim()) anchor.textContent = href;
            break;
          }
          case "image":
            // Only the authenticated attachment UI may load images.
            parent.append(token.text || token.raw);
            break;
          case "html":
            if (token.block) child(parent, "p").textContent = token.raw;
            else parent.append(token.raw);
            break;
          default:
            parent.append(token.raw ?? token.text ?? "");
        }
      }
    }

    try {
      walk(output, lexer(text, {gfm: true, breaks: true}), 0, typeof appendText === "function");
      if (!output.textContent.trim() && !output.querySelector("hr")) return fallback();
      for (const run of plainRuns) {
        const replacement = document.createDocumentFragment();
        appendText(replacement, run.data);
        if (replacement.hasChildNodes()) run.replaceWith(replacement);
      }
      return output;
    } catch {
      // Never lose a message because a post is too complex for this view.
      return fallback();
    }
  }

  window.RondclaveMarkdown = Object.freeze({render});
})();
