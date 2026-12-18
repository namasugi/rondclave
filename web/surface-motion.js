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

  function launch(layer, panel, button, source, target, { travel, unfold, settled }) {
    const destination = target?.getBoundingClientRect();
    if (!layer?.open || !valid(button) || !source || !valid(destination) || reduced.matches ||
        document.hidden || !CSS.supports('clip-path', 'inset(0 round 1px)')) return;

    const plate = document.createElement('span');
    plate.className = 'surface-launch';
    plate.setAttribute('aria-hidden', 'true');
    const actor = source.node.cloneNode(true);
    actor.removeAttribute('id');
    actor.setAttribute('class', 'surface-carry');
    actor.setAttribute('focusable', 'false');
    actor.style.color = source.color;
    plate.append(actor);
    layer.append(plate);
    // During an asset rollout, an older cached stylesheet must not leave
    // the clone and original ink in the wrong places.
    const plateStyle = getComputedStyle(plate);
    if (plateStyle.position !== 'absolute' || plateStyle.display !== 'grid') {
      plate.remove();
      return;
    }
    source.node.setAttribute('data-carry-hidden', '');
    target.setAttribute('data-carry-hidden', '');

    const center = ({left, top, width, height}) => [left + width / 2, top + height / 2];
    const from = center(source.box);
    const baseRadius = clamp(Math.min(button.width, button.height) / 2, 16, 21);
    const paperRadius = parseFloat(getComputedStyle(panel).borderRadius) || 0;
    const started = performance.now(), duration = travel + unfold;
    const lerp = (a, b, t) => a + (b - a) * t;
    const floating = t => t * t * (3 - 2 * t);
    // A gentle first push leaves the just-landed circle legible without
    // inserting a hold. The clipped paper then gains speed and settles.
    const flowering = t => t * (.65 + t * (1.7 - 1.35 * t));
    let raf, reverse, flying = true, active = true;
    panel.style.clipPath = 'inset(50% round 50%)';
    panel.dataset.surfaceLaunch = 'travel';

    function unmark() {
      plate.remove();
      source.node.removeAttribute('data-carry-hidden');
      target.removeAttribute('data-carry-hidden');
    }
    function stop() {
      if (!active) return;
      active = false;
      cancelAnimationFrame(raf);
      reverse?.cancel();
      unmark();
      panel.style.removeProperty('clip-path');
      delete panel.dataset.surfaceLaunch;
    }
    function position(bounds, [x, y], radius, width, height) {
      plate.style.width = plate.style.height = radius * 2 + 'px';
      plate.style.transform = `translate(${x - bounds.left - radius}px,${y - bounds.top - radius}px)`;
      actor.style.width = width + 'px';
      actor.style.height = height + 'px';
    }
    function paint(now) {
      const mark = target.getBoundingClientRect(), card = panel.getBoundingClientRect();
      if (document.hidden || reduced.matches || !layer.open || !source.node.isConnected ||
          !valid(mark) || !valid(card)) {
        stop();
        settled?.(true);
        return;
      }
      const end = center(mark);
      const x = end[0] - card.left, y = end[1] - card.top;
      const radius = Math.min(baseRadius, x, y, card.width - x, card.height - y);
      if (radius < 8) {
        stop();
        settled?.(true);
        return;
      }
      const elapsed = now - started;
      if (elapsed < travel) {
        const t = floating(clamp(elapsed / travel, 0, 1));
        const dx = end[0] - from[0], dy = end[1] - from[1];
        const length = Math.hypot(dx, dy);
        const bend = length ? Math.sin(Math.PI * t) * Math.min(11, length * .07) / length : 0;
        position(layer.getBoundingClientRect(),
          [lerp(from[0], end[0], t) + dy * bend, lerp(from[1], end[1], t) - dx * bend],
          lerp(baseRadius, radius, t), lerp(source.box.width, mark.width, t),
          lerp(source.box.height, mark.height, t));
      } else {
        const into = elapsed - travel;
        const ready = flowering(clamp(into / unfold, 0, 1));
        if (flying) {
          flying = false;
          panel.dataset.surfaceLaunch = 'expand';
          plate.classList.add('surface-launch-landed');
          actor.style.color = getComputedStyle(target).color;
        }
        if (plate.isConnected) {
          // The destination glyph stays fixed while the plate melts into
          // the same circle of paper beneath it. There is only ever one ink.
          position(layer.getBoundingClientRect(), end, radius, mark.width, mark.height);
          if (into >= 100) unmark();
        }
        if (elapsed >= duration) {
          stop();
          settled?.();
          return;
        }
        // Reveal the full-size paper rather than scaling it around the
        // center: the header stays still and the typography never warps.
        const insets = [y - radius, card.width - x - radius, card.height - y - radius, x - radius];
        panel.style.clipPath = `inset(${insets.map(v => v * (1 - ready) + 'px').join(' ')} round ${lerp(radius, paperRadius, ready)}px)`;
      }
      raf = requestAnimationFrame(paint);
    }
    function retreat(box, duration) {
      cancelAnimationFrame(raf);
      const [x, y] = valid(box) ? center(box) : from;
      const bounds = layer.getBoundingClientRect();
      const radius = plate.offsetWidth / 2;
      reverse = plate.animate([
        { transform: plate.style.transform, opacity: 1 },
        { transform: `translate(${x - bounds.left - radius}px,${y - bounds.top - radius}px)`, opacity: .45 }
      ], { duration, fill: 'forwards', easing: 'cubic-bezier(.28,.05,.38,1)' });
      return reverse;
    }
    paint(started);
    if (active) return { stop, retreat, get flying() { return flying; } };
  }
  function search(toolbar, tray, trigger, actions) {
    const foot = toolbar.parentElement, mark = trigger.querySelector('.icon');
    const controls = [trigger, ...actions];
    let run, raf;

    function measure(stableInk = false) {
      const bounds = foot.getBoundingClientRect();
      function rect(node) {
        const r = node.getBoundingClientRect();
        return { x: r.left - bounds.left, y: r.top - bounds.top, w: r.width, h: r.height };
      }
      const ink = rect(mark), style = getComputedStyle(mark);
      if (stableInk) {
        // The pressed icon may still be scaled down by its tap feedback.
        // Only the lift-off uses that painted size; the slot gets normal ink.
        const w = parseFloat(style.width) || ink.w, h = parseFloat(style.height) || ink.h;
        Object.assign(ink, { x: ink.x + (ink.w-w)/2, y: ink.y + (ink.h-h)/2, w, h });
      }
      return { paper: rect(toolbar), ink, buttons: controls.map(rect),
        input: rect(tray), color: style.color };
    }
    const center = ({x,y,w,h}) => [x + w / 2, y + h / 2];
    const lerp = (a,b,t) => a + (b-a) * t;
    const between = (a,b,t) => a.map((v,i) => lerp(v,b[i],t));

    function finish() {
      cancelAnimationFrame(raf);
      if (!run) return;
      run.actors.forEach(node => node.remove());
      run = null;
      for (const control of controls) control.style.removeProperty('translate');
      mark.removeAttribute('data-carry-hidden');
      toolbar.style.removeProperty('--search-reveal');
      toolbar.style.removeProperty('--search-clip-right');
      delete toolbar.dataset.searchMotion;
      delete toolbar.dataset.searchReady;
    }
    function shape(node, x, y, w, h) {
      node.style.transform = `translate(${x}px,${y}px)`;
      node.style.width = w + 'px';
      node.style.height = h + 'px';
    }
    function paint(now) {
      if (!run) return;
      if (document.hidden || reduced.matches || !foot.isConnected ||
          !foot.clientHeight || foot.clientWidth !== run.width) return finish();
      let stage;
      while ((stage = run.stages[0]) && now >= stage.at + stage.duration) {
        run[stage.key] = stage.end;
        run.stages.shift();
      }
      if (!stage) return finish();
      const t = clamp((now - stage.at) / stage.duration, 0, 1);
      // Continuous takeoff and landing; the expansion starts right after.
      run[stage.key] = lerp(stage.start, stage.end, t * t * (3 - 2 * t));
      const { closed, open, flight, spread, opening, actors: [base, paper, plate], glyph } = run;
      const [stockX, stockY] = center(closed.ink), [landX, landY] = center(open.ink);
      const [inkX, inkY] = between([stockX, stockY], [landX, landY], flight);
      // The travel is the real change in slots. A slight lift separates the
      // circle from the compact strip even on the narrower desktop sidebar.
      const lift = Math.sin(Math.PI * flight) * Math.min(8, Math.abs(landX - stockX) * .16);
      const size = 40, radius = size / 2;
      shape(plate, inkX - radius, inkY - lift - radius, size, size);
      glyph.style.width = lerp(closed.ink.w, open.ink.w, flight) + 'px';
      glyph.style.height = lerp(closed.ink.h, open.ink.h, flight) + 'px';
      const landed = flight === 1;
      plate.classList.toggle('surface-launch-landed', landed);
      glyph.style.color = landed ? open.color : closed.color;
      plate.style.setProperty('--search-round-fill', 1 - Math.min(1, spread * 7));
      toolbar.dataset.searchMotion = stage.key;
      const origin = closed.paper, destination = open.paper;
      shape(base, origin.x, origin.y, origin.w, origin.h);
      base.style.opacity = 1 - Math.min(1, spread * 5);
      shape(paper, lerp(landX - radius, destination.x, spread),
        lerp(landY - radius, destination.y, spread),
        lerp(size, destination.w, spread), lerp(size, destination.h, spread));
      paper.style.borderRadius = lerp(radius, 13, spread) + 'px';
      paper.style.opacity = landed ? 1 : 0;

      const current = opening ? open : closed;
      controls.forEach((button,i) => {
        const actual = center(current.buttons[i]);
        const from = center(closed.buttons[i]), to = center(open.buttons[i]);
        const point = between(from, to, i ? spread : flight);
        button.style.translate = `${point[0]-actual[0]}px ${point[1]-actual[1]-(i ? 0 : lift)}px`;
      });
      const inkReveal = opening ? clamp((spread - .26) / .4, 0, 1) : 0;
      toolbar.style.setProperty('--search-reveal', inkReveal);
      toolbar.style.setProperty('--search-clip-right', Math.max(0, open.input.w -
        (landX + radius + (destination.x + destination.w - landX - radius) * spread - open.input.x)) + 'px');
      toolbar.toggleAttribute('data-search-ready', inkReveal > .55);
      raf = requestAnimationFrame(paint);
    }
    function along(opening, now) {
      const stages = [], targets = opening ?
        [['flight',1,216],['spread',1,330]] : [['spread',0,235],['flight',0,170]];
      for (const [key,end,time] of targets) {
        const start = run[key], distance = Math.abs(end-start);
        if (distance < .001) { run[key] = end; continue; }
        const duration = Math.max(60, time * distance);
        stages.push({ key, start, end, duration, at: now });
        now += duration;
      }
      run.opening = opening;
      run.stages = stages;
    }
    function move(opening, apply) {
      const width = foot.clientWidth;
      if (!width || document.hidden || reduced.matches || !mark ||
          getComputedStyle(toolbar).getPropertyValue('--search-lift').trim() !== '1') {
        finish();
        apply();
        return;
      }
      if (run && run.width !== width) finish();
      if (run) {
        cancelAnimationFrame(raf);
        apply();
      } else {
        const before = measure();
        toolbar.dataset.searchMotion = 'prep';
        apply();
        const after = measure(true);
        const [closed,open] = opening ? [before,after] : [after,before];
        if (!(open.paper.w > closed.paper.w + 12 && closed.ink.w > 0 && open.ink.w > 0)) {
          delete toolbar.dataset.searchMotion;
          return;
        }
        const actors = ['search-paper','search-paper','surface-launch search-round'].map(name => {
          const node = document.createElement('span');
          node.className = name;
          node.setAttribute('aria-hidden','true');
          return node;
        });
        const glyph = mark.cloneNode(true);
        glyph.setAttribute('class','surface-carry');
        glyph.setAttribute('focusable','false');
        glyph.style.color = before.color;
        actors[2].append(glyph);
        foot.append(...actors);
        mark.setAttribute('data-carry-hidden','');
        run = { closed, open, width, actors, glyph, flight: opening ? 0 : 1, spread: opening ? 0 : 1 };
      }
      const now = performance.now();
      along(opening, now);
      paint(now);
    }
    reduced.addEventListener('change', () => { if (reduced.matches) finish(); });
    document.addEventListener('visibilitychange', () => { if (document.hidden) finish(); });
    return { move, finish };
  }

  // An older app bundle calls carry() without a feature check. Let that
  // bundle keep its own paper animation if these files arrive out of order.
  function carry() {}
  return Object.freeze({ bounds, vertical, clamp, frame, open, ink, launch, search, carry, easing });
})();
