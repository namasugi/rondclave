export type FormInk = "confirm" | "cancel" | "edit" | "type" | "passkey-add";

// The check and two-form mark are drawn inline so a cached icon sheet cannot
// leave a newly icon-only control blank during an app update.
const strokes = {
  confirm: ["M3.3 11.5c.8-.8 1.8-.4 2.3.2 1.7 1.6 3.1 3.3 4.4 5 3.2-4.5 7-8.2 10.4-11.3.9-.7 2 .4 1.2 1.3-3.4 3.6-7.6 8.2-10.6 12.6-.4.6-1.1.8-1.7.2-2.1-2.2-3.6-4.6-5.9-6.4-.6-.5-.5-1.2-.1-1.6Z"],
  type: [
    "M7.5 2.8c2.7-.3 4.9 1.5 5 4.2.1 2.7-2 4.7-4.4 4.9-2.9.3-5.2-1.3-5.2-4.2 0-2.6 1.9-4.6 4.6-4.9Zm.1 1.8C6 4.8 4.7 6 4.7 7.6c0 1.7 1.4 2.6 3.2 2.5 1.5-.1 2.9-1.4 2.9-3 0-1.6-1.4-2.7-3.2-2.5Z",
    "M17.1 11.3c.5-.4 1-.4 1.4.1l4.1 4.8c.4.5.3 1-.2 1.4l-4.7 4.1c-.5.4-1 .4-1.4-.1l-4-4.6c-.4-.5-.3-.9.2-1.4l4.6-4.3Zm.5 2.1-3.5 3 3 3.4 3.5-3-3-3.4Z",
    "M15.1 4.4c2.8.1 5.2 1.9 5.9 4.3.3.9-1.2 1.4-1.6.6-.9-1.8-2.2-2.9-4.3-3.4-.9-.2-.9-1.6 0-1.5ZM3.6 14.5c.4 2 1.8 3.2 4.3 3.7 1 .2.8 1.7-.1 1.6-3.1-.3-5.1-2-5.8-4.9-.2-.9 1.4-1.4 1.6-.4Z",
  ],
  "passkey-add": [
    "M10.2 3.2c3.4 0 6 2.4 5.8 5.8-.2 3.4-3 5.7-6.1 5.5l-1.2-.2-1 1.1.1 1.8-2.2.4.1 2.2-3 .8c-.7.2-1.3-.2-1.3-.9l.2-3.6L6 12c-1-1.1-1.5-2.3-1.4-3.8.1-2.9 2.5-4.9 5.6-5Zm-.2 1.9c-2 .1-3.5 1.4-3.5 3.2 0 1.4.5 2.4 1.5 3.4l-4.6 5.2-.1 1.4.7-.2-.1-1.9 2.2-.5v-1.3l2.1-2.3c.7.4 1.3.6 2 .6 2.1.1 3.7-1.5 3.8-3.7.2-2.2-1.5-4-4-3.9Z",
    "M11.1 6.8c.9.2 1.2 1.2.7 1.9-.5.7-1.8.6-2.1-.1-.4-.9.5-2 1.4-1.8Z",
    "M18.4 12.7c.6-.1 1 .3 1 .9l-.1 2.8 2.6-.1c.7 0 1 .4 1 .9s-.4.9-.9.9l-2.7.1v2.7c0 .6-.4 1-.9 1-.6 0-.9-.3-.9-.9l.1-2.7-2.5.1c-.7 0-1.1-.3-1.1-.9 0-.5.4-.9.9-.9l2.8-.1.1-2.8c0-.6.2-.9.6-1Z",
  ],
};

export function formActionGlyph(mark: FormInk) {
  const ns = "http://www.w3.org/2000/svg";
  const svg = document.createElementNS(ns, "svg");
  svg.setAttribute("class", "icon ink-action-glyph");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("aria-hidden", "true");
  if (mark === "edit" || mark === "cancel") {
    const use = document.createElementNS(ns, "use");
    use.setAttribute("href", mark === "edit" ? "#rename-icon" : "#close-icon");
    svg.append(use);
  } else {
    svg.setAttribute("fill", "currentColor");
    for (const d of strokes[mark]) {
      const path = document.createElementNS(ns, "path");
      path.setAttribute("fill-rule", "evenodd");
      path.setAttribute("d", d);
      svg.append(path);
    }
  }
  return svg;
}

export function InkAction(props: {
  id: string;
  mark: FormInk;
  label: string;
  disabled?: boolean;
  hidden?: boolean;
  type?: "button" | "submit";
}) {
  const glyph = formActionGlyph(props.mark);
  return <button id={props.id} type={props.type ?? "button"} disabled={props.disabled} hidden={props.hidden}
    class={props.mark === "confirm" ? "ink-action primary" : "ink-action"} data-form-ink={props.mark}
    aria-label={props.label} title={props.label}>
    {glyph}<span class="ink-action-label">{props.label}</span>
  </button>;
}
