'use strict';

// Snapshots and painted transforms only; callers keep their own layer, focus,
// scroll and dismissal policy. Positions below are viewport coordinates.
window.RondclaveSurface = (() => {
  const reduced = matchMedia('(prefers-reduced-motion: reduce)');
  function valid(rect) {
    return !!rect && rect.width > 0 && rect.height > 0 &&
      Number.isFinite(rect.left + rect.top + rect.width + rect.height);
  }
  function frame(box, source, across = 0, down = across) {
    if (!valid(box) || !valid(source)) return;
    const dx = source.left + source.width / 2 - (box.left + box.width / 2);
    const dy = source.top + source.height / 2 - (box.top + box.height / 2);
    const sx = source.width / box.width, sy = source.height / box.height;
    return {
      translate: dx * (1 - across) + 'px ' + dy * (1 - down) + 'px',
      scale: (sx + (1 - sx) * across) + ' ' + (sy + (1 - sy) * down),
    };
  }
  const clamp = (value, start, end) => Math.max(start, Math.min(end, value));
  function bounds(container, gap = 8) {
    const viewport = window.visualViewport;
    const css = getComputedStyle(document.documentElement);
    const inset = key => parseFloat(css.getPropertyValue(key)) || 0;
    const x = viewport?.offsetLeft || 0, y = viewport?.offsetTop || 0;
    return {
      left: Math.max(container?.left ?? -Infinity, x + inset('--panel-safe-left')) + gap,
      right: Math.min(container?.right ?? Infinity, x + (viewport?.width || innerWidth) - inset('--panel-safe-right')) - gap,
      top: Math.max(container?.top ?? -Infinity, y + inset('--safe-top')) + gap,
      bottom: Math.min(container?.bottom ?? Infinity, y + (viewport?.height || innerHeight) - inset('--bottom')) - gap
    };
  }
  function vertical({top, bottom}, trigger, desired, preferAbove = false) {
    // The expanded paper covers the pressed control: grow downward from its
    // top edge, or upward from its bottom. Only the safe rectangle may shift it.
    const start = clamp(trigger?.top ?? top, top, bottom);
    const end = clamp(trigger?.bottom ?? bottom, top, bottom);
    const below = Math.max(0, bottom - start), above = Math.max(0, end - top);
    const up = preferAbove ? above >= desired || above >= below : below < desired && above > below;
    return { above: up, edge: up ? end : start, space: up ? above : below };
  }
  const easing = 'cubic-bezier(.22,.78,.23,1)';
  function open(node, source, duration = 220) {
    if (!node?.animate || reduced.matches || document.hidden) return;
    const first = frame(node.getBoundingClientRect(), source);
    if (!first) return;
    return node.animate([
      { ...first, opacity: .55, transformOrigin: 'center' },
      { translate: '0 0', scale: '1', opacity: 1, transformOrigin: 'center' },
    ], { duration, easing, fill: 'backwards' });
  }
  function ink(node) {
    const box = node?.getBoundingClientRect();
    if (valid(box)) return { node, box, color: getComputedStyle(node).color };
  }

  function carry(layer, panel, source, target, duration) {
    if (!layer?.open || !source || !target || reduced.matches || document.hidden) return;
    const actor = source.node.cloneNode(true);
    actor.removeAttribute('id');
    actor.setAttribute('class', 'surface-carry');
    actor.setAttribute('aria-hidden', 'true');
    actor.setAttribute('focusable', 'false');
    actor.style.width = source.box.width + 'px';
    actor.style.height = source.box.height + 'px';
    actor.style.color = source.color;
    const targetColor = getComputedStyle(target).color;
    // The trigger's badge, button hit area and accessible name stay in place.
    source.node.setAttribute('data-carry-hidden', '');
    target.setAttribute('data-carry-hidden', '');
    layer.append(actor);

    let raf, recolored = false;
    const start = performance.now(), inkTime = 72;
    function settle() {
      cancelAnimationFrame(raf);
      actor.remove();
      source.node.removeAttribute('data-carry-hidden');
      target.removeAttribute('data-carry-hidden');
    }
    function paint(now) {
      if (document.hidden || reduced.matches || !layer.open ||
          !source.node.isConnected || !target.isConnected) return settle();

      const bounds = layer.getBoundingClientRect(), moving = panel.getBoundingClientRect();
      const mark = target.getBoundingClientRect();
      const sx = moving.width / panel.offsetWidth, sy = moving.height / panel.offsetHeight;
      if (!(sx > 0 && sy > 0 && mark.width > 0 && mark.height > 0)) return settle();

      // Read the destination in the card's untransformed frame. It can
      // move while the notification list resizes or its anchor settles.
      const tx = panel.offsetLeft + (mark.left + mark.width / 2 - moving.left) / sx;
      const ty = panel.offsetTop + (mark.top + mark.height / 2 - moving.top) / sy;
      const { left, top, width, height } = source.box;
      const x0 = left + width / 2 - bounds.left, y0 = top + height / 2 - bounds.top;
      const progress = Math.max(0, Math.min(1, (now - start) / duration));
      // Keep the deceleration, with more visible travel in the middle.
      const eased = 1 - (1 - progress) ** 2.2;
      const x = x0 + (tx - x0) * eased - width / 2;
      const y = y0 + (ty - y0) * eased - height / 2;
      const scaleX = 1 + (mark.width / sx / width - 1) * eased;
      const scaleY = 1 + (mark.height / sy / height - 1) * eased;
      actor.style.transform = `translate(${x}px,${y}px) scale(${scaleX},${scaleY})`;
      if (progress === 1 && !recolored) {
        recolored = true;
        actor.style.color = targetColor;
      }
      if (now - start >= duration + inkTime) return settle();
      raf = requestAnimationFrame(paint);
    }
    paint(start);
    return settle;
  }
  return Object.freeze({ bounds, vertical, clamp, frame, open, ink, carry, easing });
})();
