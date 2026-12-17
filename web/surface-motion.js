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

  function carry(layer, panel, source, target, opening) {
    if (!layer?.open || !source || !target || !opening || reduced.matches || document.hidden) return;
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

    let raf, folded, landed;
    const { duration } = opening.effect.getTiming();
    const inkTime = 72;
    function settle() {
      cancelAnimationFrame(raf);
      actor.remove();
      source.node.removeAttribute('data-carry-hidden');
      target.removeAttribute('data-carry-hidden');
    }
    function paint(now) {
      if (document.hidden || reduced.matches || !layer.open ||
          !source.node.isConnected || !target.isConnected) return settle();

      const bounds = layer.getBoundingClientRect(), mark = target.getBoundingClientRect();
      if (!valid(mark)) return settle();
      const scale = getComputedStyle(panel).scale || '1';
      const [sx, sy = sx] = scale.split(' ').map(value => Number(value) || 1);
      const mx = mark.left + mark.width / 2, my = mark.top + mark.height / 2;
      folded ??= { mx, my, sx, sy };
      const finished = opening.playState === 'finished' || opening.currentTime >= duration;
      const grown = (scale, start) => finished ? 1 : Math.abs(1 - start) > .002
        ? clamp((scale - start) / (1 - start), 0, 1)
        : clamp((opening.currentTime || 0) / duration, 0, 1);
      const px = grown(sx, folded.sx), py = grown(sy, folded.sy);
      // The paper unfolds more across than down in its first beat. Follow its
      // actual header position, fading out the initial offset on each axis
      // with that axis's rendered scale. There is no independent flight easing.
      const { left, top, width, height } = source.box;
      const x = mx + (left + width / 2 - folded.mx) * (1 - px) - bounds.left - width / 2;
      const y = my + (top + height / 2 - folded.my) * (1 - py) - bounds.top - height / 2;
      const scaleX = 1 + (mark.width / sx / width - 1) * px;
      const scaleY = 1 + (mark.height / sy / height - 1) * py;
      actor.style.transform = `translate(${x}px,${y}px) scale(${scaleX},${scaleY})`;
      if (finished && landed == null) {
        landed = now;
        actor.style.color = targetColor;
      }
      if (landed != null && now - landed >= inkTime) return settle();
      raf = requestAnimationFrame(paint);
    }
    paint(performance.now());
    return settle;
  }
  return Object.freeze({ bounds, vertical, clamp, frame, open, ink, carry, easing });
})();
