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

  // A small bounded SVG shape joins the same two painted surfaces. No
  // SVG filters or translucent haze (the bridge isn't in the hit tree).
  const dot = ([x,y],[u,v]) => x*u+y*v;
  const unit = (x,y) => {
    const length=Math.hypot(x,y);
    return length ? [x/length,y/length] : [0,-1];
  };
  function smooth(a,b,n) {
    const t=clamp((n-a)/(b-a),0,1);
    return t*t*(3-2*t);
  }
  // Position and *tangent* of the same path. The takeoff shape and the paper
  // travel share this rather than picking a direction from an axis-aligned gap.
  function arc(from,to,t,rise) {
    const dx=to[0]-from[0], dy=to[1]-from[1];
    const [ux,uy]=unit(dx,dy);
    const bend=Math.sin(Math.PI*t)*rise, drift=Math.PI*Math.cos(Math.PI*t)*rise;
    return { x:from[0]+dx*t+uy*bend, y:from[1]+dy*t-ux*bend,
      heading:unit(dx+uy*drift,dy-ux*drift) };
  }
  const bendLimit = length => Math.min(11,length*.07);
  function directional(toolbar) {
    return getComputedStyle(toolbar).getPropertyValue('--toolbar-directional-drop').trim()==='1';
  }
  function skin(plate,heading,strain) {
    if (!plate) return;
    if (strain <= .001) return plate.style.removeProperty('--drop-stretch');
    const angle=Math.atan2(heading[1],heading[0]);
    plate.style.setProperty('--drop-stretch',
      `rotate(${angle}rad) scale(${1+.23*strain},${1-.09*strain})`);
  }
  let liquidId=0;
  function liquid(host,vector=false) {
    const ns = 'http://www.w3.org/2000/svg';
    const svg = document.createElementNS(ns, 'svg');
    const path = document.createElementNS(ns, 'path');
    svg.setAttribute('class','lift-liquid');
    svg.setAttribute('aria-hidden','true');
    svg.setAttribute('focusable','false');
    const pull=vector ? document.createElementNS(ns,'path') : null;
    if (pull) svg.append(pull);
    // A grouped sheet's top-layer bead is lit while the source stays under
    // its scrim. Match the source's exact shade at the root and interpolate
    // towards bare paper, otherwise the base of the lip looks stuck on.
    const shade=pull && host.querySelector('.layer-shade');
    const channels=shade && getComputedStyle(shade).backgroundColor.match(/[\d.]+/g)?.map(Number);
    let gradient, startStop;
    if (channels?.length>=3 && CSS.supports('stop-color','color-mix(in srgb, white, black)')) {
      const defs=document.createElementNS(ns,'defs');
      gradient=document.createElementNS(ns,'linearGradient');
      startStop=document.createElementNS(ns,'stop');
      const endStop=document.createElementNS(ns,'stop');
      gradient.id=`toolbar-water-tone-${++liquidId}`;
      gradient.setAttribute('gradientUnits','userSpaceOnUse');
      startStop.setAttribute('offset','0');
      endStop.setAttribute('offset','1');
      endStop.style.stopColor='var(--tile)';
      gradient.append(startStop,endStop);
      defs.append(gradient);
      svg.prepend(defs);
      path.style.fill=pull.style.fill=`url(#${gradient.id})`;
    }
    svg.append(path);
    host.prepend(svg);
    const hide = () => {
      svg.removeAttribute('data-lift-linked');
      svg.removeAttribute('data-lift-pulling');
    };
    function legacy(box, x, y, radius) {
      if (!box || radius < 8) return hide();
      const bx = clamp(x, box.x, box.x + box.w), by = clamp(y, box.y, box.y + box.h);
      const direction = [x-bx,y-by], d = Math.hypot(...direction);
      const gap = d - radius;
      if (gap < -3 || gap >= 46) return hide();
      const [ux,uy] = direction.map(v=>v/d), nx = -uy, ny = ux;
      const thickness = Math.min(10,radius*.58) * (1 - clamp(gap,0,46)/46) ** .8;
      const back = Math.sqrt(radius * radius - thickness * thickness);
      const a = [bx-ux*5,by-uy*5], b = [x-ux*back,y-uy*back];
      const left = Math.min(a[0],b[0])-15, top = Math.min(a[1],b[1])-15;
      const w = Math.abs(a[0]-b[0])+30, h = Math.abs(a[1]-b[1])+30;
      const vertex = ([px,py], normal, along=0) =>
        (px-left+normal*nx+along*ux).toFixed(2)+' '+(py-top+normal*ny+along*uy).toFixed(2);
      const reach = Math.hypot(a[0]-b[0],a[1]-b[1]);
      const neck = thickness * .38;
      path.setAttribute('d', `M${vertex(a,thickness)} C${vertex(a,neck,reach*.55)} ${vertex(b,neck,-reach*.4)} ${vertex(b,thickness)} L${vertex(b,-thickness)} C${vertex(b,-neck,-reach*.4)} ${vertex(a,-neck,reach*.55)} ${vertex(a,-thickness)} Z`);
      svg.setAttribute('width',w);
      svg.setAttribute('height',h);
      svg.style.transform = `translate(${left}px,${top}px)`;
      svg.setAttribute('data-lift-linked','');
    }
    function draw(box,x,y,radius,seed,heading) {
      if (!vector || !seed || !heading) {
        pull?.removeAttribute('d');
        svg.removeAttribute('data-lift-pulling');
        legacy(box,x,y,radius);
        return 0;
      }
      if (!box || radius < 8) { hide(); return 0; }
      const [ux,uy]=heading, nx=-uy, ny=ux;
      const progress=dot([x-seed[0],y-seed[1]],heading);
      if (progress <= .4) { hide(); return 0; }

      // Cast from the actual tapped slot in the actual flight direction into
      // the shrinking pill. A rounded boundary matters for the + at its end;
      // the closest point of its *box* can attach to the wrong side entirely.
      const {x:l,y:t,w,h}=box, r=Math.min(13,w/2,h/2);
      const cx=l+w/2, cy=t+h/2;
      function outside(px,py) {
        const dx=Math.abs(px-cx)-(w/2-r), dy=Math.abs(py-cy)-(h/2-r);
        return Math.hypot(Math.max(0,dx),Math.max(0,dy))+Math.min(0,Math.max(dx,dy))-r;
      }
      const gap=outside(x,y)-radius;
      const stretch=smooth(.4,19,progress)*(1-smooth(22,50,gap));
      if (stretch <= .001) { hide(); return 0; }
      const sx=clamp(seed[0],l+r,l+w-r), sy=clamp(seed[1],t+r,t+h-r);
      let lo=0, hi=Math.hypot(w,h);
      for (let i=0;i<11;i++) {
        const d=(lo+hi)/2;
        if (outside(sx+d*ux,sy+d*uy)<=0) lo=d;
        else hi=d;
      }
      const ax=sx+lo*ux, ay=sy+lo*uy;
      const [ex,ey]=unit(outside(ax+.5,ay)-outside(ax-.5,ay),outside(ax,ay+.5)-outside(ax,ay-.5));
      let tx=-ey, ty=ex;
      if (dot([tx,ty],[nx,ny])<0) { tx=-tx; ty=-ty; }
      const protrude=20*stretch;
      const neckOn=gap>-5 && gap<34;
      const pinch=1-smooth(2,34,gap);
      const mouth=10+7*stretch;
      const neck=Math.max(.36,radius*.31*pinch);
      const back=Math.sqrt(Math.max(0,radius*radius-neck*neck));
      const bx=x-ux*back, by=y-uy*back;
      // All coordinates are local to a tight view box. We paint the elastic
      // lip even after the neck pinches off, so the edge relaxes in place.
      const left=ax-32+Math.min(0,neckOn ? bx-ax : 0), top=ay-32+Math.min(0,neckOn ? by-ay : 0);
      const spanX=64+(neckOn ? Math.abs(bx-ax) : 0), spanY=64+(neckOn ? Math.abs(by-ay) : 0);
      const vertex=(px,py)=>(px-left).toFixed(2)+' '+(py-top).toFixed(2);
      const root=(side,wide=mouth, inset=6)=>vertex(ax+tx*side*wide-ex*inset,ay+ty*side*wide-ey*inset);
      const crest=(distance,side)=>vertex(ax+ux*distance+nx*side,ay+uy*distance+ny*side);
      pull.setAttribute('d',`M${root(1)} C${root(1,mouth*.7,2)} ${crest(protrude,6*stretch)} ${crest(protrude,0)} C${crest(protrude,-6*stretch)} ${root(-1,mouth*.7,2)} ${root(-1)} Z`);
      if (neckOn) {
        const point=(side,forward=0)=>vertex(bx+nx*side+ux*forward,by+ny*side+uy*forward);
        const reach=Math.hypot(bx-ax,by-ay);
        const throat=Math.max(.18,neck*.38);
        path.setAttribute('d',`M${root(1,mouth*.54)} C${crest(reach*.49,throat)} ${point(throat,-reach*.33)} ${point(neck,3)} L${point(-neck,3)} C${point(-throat,-reach*.33)} ${crest(reach*.49,-throat)} ${root(-1,mouth*.54)} Z`);
      } else path.removeAttribute('d');
      if (gradient) {
        const alpha=(channels[3] ?? 1)*parseFloat(getComputedStyle(shade).opacity);
        const paint=`rgb(${channels.slice(0,3).join(' ')})`;
        startStop.style.stopColor=`color-mix(in srgb, var(--tile), ${paint} ${alpha*100}%)`;
        const tip=Math.max(23,dot([bx-ax,by-ay],heading));
        gradient.setAttribute('x1',ax-left+ux*5);
        gradient.setAttribute('y1',ay-top+uy*5);
        gradient.setAttribute('x2',ax-left+ux*tip);
        gradient.setAttribute('y2',ay-top+uy*tip);
      }
      svg.setAttribute('width',spanX);
      svg.setAttribute('height',spanY);
      svg.style.transform=`translate(${left}px,${top}px)`;
      svg.toggleAttribute('data-lift-linked',neckOn);
      svg.setAttribute('data-lift-pulling','');
      return stretch;
    }
    return {draw, hide, remove:()=>svg.remove()};
  }

  function toolbarLift(trigger, painted) {
    const toolbar=trigger.closest('#sidebar-tools');
    if (!toolbar || getComputedStyle(toolbar).getPropertyValue('--toolbar-drop').trim()!=='1') return;
    const others=[...toolbar.querySelectorAll('button')].filter(n=>n!==trigger);
    const width=trigger.offsetWidth, margin=parseFloat(getComputedStyle(trigger).marginInlineStart)||0;
    const fromWidth=painted?.width || toolbar.getBoundingClientRect().width;
    const vector=directional(toolbar);
    const initial=others.map(node=>node.getBoundingClientRect().left);
    if (!width || !fromWidth) return;
    const lerp=(a,b,t)=>a+(b-a)*t;
    let shown, start, resting, raf, backWater;
    const place=(w,button,gap,offsets) => {
      shown={w,button,gap,offsets};
      toolbar.style.setProperty('--source-width',w+'px');
      trigger.style.setProperty('--source-button-width',button+'px');
      trigger.style.setProperty('--source-gap',gap+'px');
      others.forEach((node,i)=>{node.style.translate=offsets[i]+'px';});
    };
    const reset = () => {
      cancelAnimationFrame(raf);
      backWater?.remove();
      backWater=undefined;
      if (shown) {
        // Commit the resting layout while width transitions are still off.
        // In particular, don't let the old toolbar CSS ease the last few
        // pixels after the modal's animation has already handed back focus.
        toolbar.style.setProperty('--source-width',natural());
        trigger.style.setProperty('--source-button-width',width+'px');
        trigger.style.setProperty('--source-gap',margin+'px');
        toolbar.getBoundingClientRect();
      }
      delete toolbar.dataset.toolbarLift;
      delete trigger.dataset.toolbarLifted;
      toolbar.style.removeProperty('--source-width');
      trigger.style.removeProperty('--source-button-width');
      trigger.style.removeProperty('--source-gap');
      others.forEach(node=>node.style.removeProperty('translate'));
      resting=shown=start=undefined;
    };
    const natural = () => toolbar.closest('[data-searching]') ? '100%' : '164px';
    const begin = () => {
      toolbar.dataset.toolbarLift='';
      trigger.dataset.toolbarLifted='';
      toolbar.style.setProperty('--source-width',natural());
      trigger.style.setProperty('--source-button-width',width+'px');
      trigger.style.setProperty('--source-gap',margin+'px');
      resting=toolbar.getBoundingClientRect().width;
      place(fromWidth,width,margin,others.map(()=>0));
      start=others.map((node,i)=>initial[i]-node.getBoundingClientRect().left);
      place(fromWidth,width,margin,start);
    };
    const shift = growth => {
      if (!shown) return;
      place(lerp(fromWidth,resting-width-margin,growth),width*(1-growth),margin*(1-growth),
        start.map(v=>v*(1-growth)));
    };
    const home = () => {
      if (!shown) return trigger.getBoundingClientRect();
      const old=shown;
      toolbar.style.setProperty('--source-width',natural());
      trigger.style.setProperty('--source-button-width',width+'px');
      trigger.style.setProperty('--source-gap',margin+'px');
      const target=trigger.getBoundingClientRect();
      resting=toolbar.getBoundingClientRect().width;
      place(old.w,old.button,old.gap,old.offsets);
      return target;
    };
    const restore = (duration, layer, bead, anchor, motion) => {
      if (!shown) return;
      const before=shown, started=performance.now();
      // Older app bundles don't pass an anchor on an interrupted flight.
      if (layer && bead) backWater=liquid(layer,vector && !!anchor);
      function paint(now) {
        if (!shown) return;
        const raw=clamp((now-started)/duration,0,1), t=raw**1.65;
        if (raw===1) return reset();
        place(lerp(before.w,resting,t),lerp(before.button,width,t),lerp(before.gap,margin,t),
          before.offsets.map(v=>v*(1-t)));
        if (backWater) {
          const plate=bead(), orb=plate?.getBoundingClientRect();
          const bar=toolbar.getBoundingClientRect(), layout=layer.getBoundingClientRect();
          if (orb && orb.width<130 && orb.height<150) {
            const cX=orb.left+orb.width/2, cY=orb.top+orb.height/2;
            const seed=anchor && [anchor.left+anchor.width/2-layout.left,anchor.top+anchor.height/2-layout.top];
            const pos=motion?.(raw);
            const heading=pos?.heading || (seed && unit(cX-layout.left-seed[0],cY-layout.top-seed[1]));
            const r=Math.min(20,orb.width/2,orb.height/2);
            const box={x:bar.left-layout.left,y:bar.top-layout.top,w:bar.width,h:bar.height};
            const strain=backWater.draw(box,cX-layout.left,cY-layout.top,r,seed,heading);
            if (heading) skin(plate,heading,strain||0);
          } else backWater.hide();
        }
        raf=requestAnimationFrame(paint);
      }
      paint(started);
    };
    return {begin,shift,home,restore,reset,vector,rect:()=>toolbar.getBoundingClientRect(),
      ink:()=>getComputedStyle(trigger.querySelector('.icon')).color};
  }

  function flightFraction(phase, length, peel) {
    if (!peel || length <= 160) return phase*phase*(3-2*phase);
    // Spend the first local part stretching the neck, even when the flight
    // crosses the entire phone. Both joins preserve velocity.
    const connect=.22, head=.47, reach=Math.min(.42,86/length);
    const tangent=reach*.51, speed=(reach-tangent)/(head-connect);
    if (phase < connect) {
      const f=phase/connect, slope=speed*connect/tangent;
      return tangent*f*f*(3-slope+f*(slope-2));
    }
    if (phase < head) return tangent+(phase-connect)*speed;
    const f=(phase-head)/(1-head), slope=speed*(1-head)/(1-reach);
    return reach+(1-reach)*f*(slope+f*(3-2*slope+f*(slope-2)));
  }

  function launch(layer, panel, button, source, target, { travel, unfold, settled, lift }) {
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
    const water=lift && liquid(layer, lift.vector);
    lift?.begin();
    source.node.setAttribute('data-carry-hidden', '');
    target.setAttribute('data-carry-hidden', '');

    const center = ({left, top, width, height}) => [left + width / 2, top + height / 2];
    const from = center(source.box);
    const baseRadius = clamp(Math.min(button.width, button.height) / 2, 16, 21);
    const paperRadius = parseFloat(getComputedStyle(panel).borderRadius) || 0;
    const started = performance.now(), duration = travel + unfold;
    const lerp = (a, b, t) => a + (b - a) * t;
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
      water?.remove();
      unmark();
      panel.style.removeProperty('clip-path');
      delete panel.dataset.surfaceLaunch;
    }
    function interrupt() {
      stop();
      lift?.reset();
      settled?.(true);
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
        interrupt();
        return;
      }
      const end = center(mark);
      const x = end[0] - card.left, y = end[1] - card.top;
      const radius = Math.min(baseRadius, x, y, card.width - x, card.height - y);
      if (radius < 8) return interrupt();
      const elapsed = now - started;
      if (elapsed < travel) {
        const phase=clamp(elapsed/travel,0,1);
        const dx = end[0] - from[0], dy = end[1] - from[1];
        const length = Math.hypot(dx, dy);
        const t=flightFraction(phase,length,!!lift);
        const layout=layer.getBoundingClientRect();
        const {x,y,heading}=arc(from,end,t,bendLimit(length));
        const bead=lerp(baseRadius, radius, t);
        position(layout,[x,y],bead,lerp(source.box.width, mark.width, t),
          lerp(source.box.height, mark.height, t));
        if (lift) {
          lift.shift(1-(1-phase)**2.25);
          const bar=lift.rect();
          const strain=water.draw({x:bar.left-layout.left,y:bar.top-layout.top,w:bar.width,h:bar.height},
            x-layout.left,y-layout.top,bead,[from[0]-layout.left,from[1]-layout.top],heading);
          skin(plate,heading,strain||0);
        }
      } else {
        const into = elapsed - travel;
        const ready = flowering(clamp(into / unfold, 0, 1));
        if (flying) {
          flying = false;
          lift?.shift(1);
          water?.hide();
          plate.style.removeProperty('--drop-stretch');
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
      water?.hide();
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
    if (active) return { stop, retreat, plate, get flying() { return flying; } };
  }
  function returnDrop(layer,panel,mark,home,clip,lift,done) {
    const card=panel.getBoundingClientRect(), ink=mark?.getBoundingClientRect();
    if (!layer?.open || !valid(ink) || !valid(card) || !valid(home)) return;
    const source=[ink.left+ink.width/2,ink.top+ink.height/2];
    const target=[home.left+home.width/2,home.top+home.height/2];
    const x=source[0]-card.left, y=source[1]-card.top;
    const radius=Math.min(21,x,y,card.width-x,card.height-y);
    if (radius<10) return;
    const plate=document.createElement('span');
    const glyph=mark.cloneNode(true);
    glyph.removeAttribute('id');
    glyph.setAttribute('class','surface-carry');
    glyph.setAttribute('focusable','false');
    glyph.style.width=ink.width+'px';
    glyph.style.height=ink.height+'px';
    glyph.style.color=getComputedStyle(mark).color;
    plate.className='surface-launch returning-drop';
    plate.setAttribute('aria-hidden','true');
    plate.style.width=plate.style.height=radius*2+'px';
    plate.style.visibility='hidden';
    plate.append(glyph);
    layer.append(plate);

    const foldTime=148, rejoinTime=218;
    const timing={duration:foldTime,fill:'forwards',easing:'cubic-bezier(.4,.05,.45,1)'};
    const insets=[y-radius,card.width-x-radius,card.height-y-radius,x-radius];
    const paper=panel.animate([
      {clipPath:clip || `inset(0 round ${getComputedStyle(panel).borderRadius})`},
      {clipPath:`inset(${insets.map(n=>n+'px').join(' ')} round ${radius}px)`},
    ],timing);
    let raf, stopped=false;
    function stop() {
      stopped=true;
      paper.onfinish=null;
      paper.cancel();
      cancelAnimationFrame(raf);
      plate.remove();
      mark.removeAttribute('data-carry-hidden');
      panel.style.removeProperty('clip-path');
    }
    paper.onfinish=()=>{
      if (stopped) return;
      panel.style.clipPath='inset(50% round 50%)';
      paper.cancel();
      mark.setAttribute('data-carry-hidden','');
      plate.style.visibility='visible';
      const started=performance.now(), length=Math.hypot(target[0]-source[0],target[1]-source[1]);
      const trace=phase=>arc(target,source,flightFraction(1-phase,length,true),bendLimit(length));
      function move(now) {
        const phase=clamp((now-started)/rejoinTime,0,1);
        const bounds=layer.getBoundingClientRect();
        const {x,y}=trace(phase);
        plate.style.transform=`translate(${x-bounds.left-radius}px,${y-bounds.top-radius}px)`;
        if (phase>.84) glyph.style.color=lift.ink();
        if (phase===1) done();
        else raf=requestAnimationFrame(move);
      }
      move(started);
      lift.restore(rejoinTime,layer,()=>plate,home,trace);
    };
    return {stop,duration:foldTime+rejoinTime};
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
      run.water?.remove();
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
      // The travel is the real change in slots. A subtle lift emphasizes the
      // tangent: left for the loupe moving left, right for the reverse layout.
      const lift=Math.min(8,Math.abs(landX-stockX)*.16);
      const dX=landX-stockX, dY=landY-stockY;
      const inkX=stockX+dX*flight, inkY=stockY+dY*flight;
      const climb=Math.sin(Math.PI*flight)*lift;
      const heading=unit(dX,dY-Math.PI*Math.cos(Math.PI*flight)*lift);
      const size = 40, radius = size / 2;
      shape(plate, inkX - radius, inkY - climb - radius, size, size);
      glyph.style.width = lerp(closed.ink.w, open.ink.w, flight) + 'px';
      glyph.style.height = lerp(closed.ink.h, open.ink.h, flight) + 'px';
      const landed = flight === 1;
      plate.classList.toggle('surface-launch-landed', landed);
      glyph.style.color = landed ? open.color : closed.color;
      plate.style.setProperty('--search-round-fill', 1 - Math.min(1, spread * 7));
      toolbar.dataset.searchMotion = stage.key;
      const origin = closed.paper, destination = open.paper;
      const shrink = run.slot * flight;
      const remaining = {x:origin.x+shrink/2,y:origin.y,w:origin.w-shrink,h:origin.h};
      shape(base, remaining.x, remaining.y, remaining.w, remaining.h);
      base.style.opacity = 1 - Math.min(1, spread * 5);
      if (landed) run.water?.hide();
      const stretch=landed ? 0 : run.water?.draw(remaining,inkX,inkY-climb,radius,[stockX,stockY],heading);
      skin(plate,heading,stretch||0);
      shape(paper, lerp(landX - radius, destination.x, spread),
        lerp(landY - radius, destination.y, spread),
        lerp(size, destination.w, spread), lerp(size, destination.h, spread));
      paper.style.borderRadius = lerp(radius, 13, spread) + 'px';
      paper.style.opacity = landed ? 1 : 0;

      const current = opening ? open : closed;
      controls.forEach((button,i) => {
        const actual = center(current.buttons[i]);
        const from = center(closed.buttons[i]), to = center(open.buttons[i]);
        if (i) from[0] -= shrink / 2;
        const point = between(from, to, i ? spread : flight);
        button.style.translate = `${point[0]-actual[0]}px ${point[1]-actual[1]-(i ? 0 : climb)}px`;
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
        // An older stylesheet already has the two-phase search but not
        // the liquid SVG positioning. Keep that animation during rollout.
        const drops=getComputedStyle(toolbar).getPropertyValue('--toolbar-drop').trim()==='1';
        const gap=parseFloat(getComputedStyle(actions[0]).marginInlineStart)||0;
        const slot=drops ? closed.buttons[0].w+gap : 0;
        run = { closed, open, width, actors, glyph, slot, water:drops ? liquid(foot,directional(toolbar)) : null,
          flight: opening ? 0 : 1, spread: opening ? 0 : 1 };
      }
      const now = performance.now();
      along(opening, now);
      paint(now);
    }
    reduced.addEventListener('change', () => { if (reduced.matches) finish(); });
    document.addEventListener('visibilitychange', () => { if (document.hidden) finish(); });
    const footprint = () => run?.actors[run.spread<.22 ? 0 : 1].getBoundingClientRect();
    return {move,finish,footprint};
  }

  // An older app bundle calls carry() without a feature check. Let that
  // bundle keep its own paper animation if these files arrive out of order.
  function carry() {}
  return Object.freeze({ bounds, vertical, clamp, frame, open, ink, launch, returnDrop, toolbarLift, search, carry, easing });
})();
