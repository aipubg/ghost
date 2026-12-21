// Ghost's room: the Home page drawn as a futuristic personal room (2D SVG built in one-point
// perspective, with parallax for depth). Self-contained: app.html calls
// GhostRoom.mount(host, api) and the room talks to Ghost only through `api`.
//
// The character is not part of the room. It goes on the glow pad in the middle:
//   GhostRoom.setCharacter({ src, kind })   kind: 'image' | 'video' (alpha WebM/PNG/WebP/GIF)
//   GhostRoom.clearCharacter()
// setCharacter plays the portal arrival. A 3D (GLB) character can later replace the stage
// element (.gr-stage) without touching the room.
(function () {
  'use strict';
  const NS = 'http://www.w3.org/2000/svg';
  const W = 1600, H = 900;
  // Where the walls meet: back wall corners, in the 1600x900 picture.
  const BL = 600, BR = 1170, BT = 120, BB = 650;
  const PAD = { x: 885, y: 742 };
  // The picture is drawn wider than 1600 so it can be framed to any window: the room is placed
  // so the pad sits in the open space between Ghost's sidebar and the conversation panel.
  const XL = -400, XR = 2000;
  const CHAR_KEY = 'ghost.room.character';

  // Points on the left and right walls: x along the wall, f from top (0) to floor (1).
  const leftY = (x, f) => { const t = x * (BT / BL); const b = 900 - x * ((900 - BB) / BL); return t + f * (b - t); };
  const rightY = (x, f) => { const k = (x - BR) / (W - BR); const t = BT - k * BT; const b = BB + k * (900 - BB); return t + f * (b - t); };
  const P = pts => pts.map(p => p[0].toFixed(1) + ',' + p[1].toFixed(1)).join(' ');

  // A seeded random, so the city and the textures look the same on every start.
  function rng(seed) { let s = seed >>> 0; return () => ((s = (s * 1664525 + 1013904223) >>> 0) / 4294967296); }

  const css = `
.gr{position:relative;width:100%;height:100%;overflow:hidden;background:#04070f;color:#dcecff;user-select:none;font-family:inherit}
.gr{--rl:var(--room-left,0px);--rr:var(--room-right,0px)}
.gr svg.gr-scene{position:absolute;inset:0;width:100%;height:100%;display:block}
.gr .gr-clock{font-family:inherit}
.gr .gr-par{transition:transform .25s ease-out;will-change:transform}
.gr .hot{cursor:pointer}
.gr .hot .hl{opacity:0;transition:opacity .2s}
.gr .hot:hover .hl,.gr .hot:focus-visible .hl{opacity:1}
.gr .hot .tag{opacity:.0;transition:opacity .2s,transform .2s;transform:translateY(6px)}
.gr .hot:hover .tag,.gr .hot:focus-visible .tag,.gr.show-tags .hot .tag{opacity:1;transform:none}
.gr .hot:focus{outline:none}
.gr .neon{animation:grNeon 6s ease-in-out infinite}
.gr .twinkle{animation:grTw 4s ease-in-out infinite}
.gr .padring{transform-origin:${PAD.x}px ${PAD.y}px;transform-box:view-box;animation:grRing 3.6s ease-out infinite}
.gr .padring.b{animation-delay:1.2s}.gr .padring.c{animation-delay:2.4s}
.gr .screenglow{animation:grScreen 7s ease-in-out infinite}
@keyframes grNeon{0%,100%{opacity:1}50%{opacity:.82}}
@keyframes grTw{0%,100%{opacity:.25}50%{opacity:1}}
@keyframes grRing{0%{transform:scale(.55);opacity:.0}25%{opacity:.75}100%{transform:scale(1.35);opacity:0}}
@keyframes grScreen{0%,100%{opacity:.85}50%{opacity:1}}
.gr .portal{transform-origin:${PAD.x}px ${PAD.y}px;transform-box:view-box;opacity:0}
.gr.spawning .portal{animation:grPortal 2.6s ease-in-out forwards}
.gr .beam{transform-origin:${PAD.x}px ${PAD.y}px;transform-box:view-box;opacity:0}
.gr.spawning .beam{animation:grBeam 2.6s ease-in-out forwards}
@keyframes grPortal{0%{opacity:0;transform:scale(.2)}25%{opacity:1;transform:scale(1)}70%{opacity:1;transform:scale(1.05)}100%{opacity:0;transform:scale(.6)}}
@keyframes grBeam{0%{opacity:0;transform:scaleY(0)}30%{opacity:.9;transform:scaleY(1)}70%{opacity:.7}100%{opacity:0;transform:scaleY(1)}}
.gr .gr-stage{width:100%;height:100%;display:flex;align-items:flex-end;justify-content:center;pointer-events:none}
.gr .gr-stage>img,.gr .gr-stage>video{max-width:100%;max-height:100%;object-fit:contain;filter:drop-shadow(0 0 18px rgba(40,170,255,.55));opacity:1;transition:opacity .9s ease,transform .9s ease}
.gr.spawning .gr-stage>img,.gr.spawning .gr-stage>video{animation:grArrive 2.6s ease-out both}
@keyframes grArrive{0%,35%{opacity:0;transform:translateY(40px) scale(.92);filter:drop-shadow(0 0 40px #3cf) brightness(2.2)}80%{opacity:1;filter:drop-shadow(0 0 24px #3cf) brightness(1.3)}100%{opacity:1;transform:none}}
.gr .gr-bubble{position:absolute;top:18px;right:calc(var(--rr) + 20px);max-width:min(380px,44%);padding:14px 16px;border-radius:16px;background:rgba(6,18,40,.72);border:1px solid rgba(60,170,255,.55);box-shadow:0 0 24px rgba(30,140,255,.35),inset 0 0 18px rgba(30,140,255,.15);backdrop-filter:blur(8px)}
.gr .gr-bubble b{display:block;font-size:19px;margin-bottom:4px;color:#fff}
.gr .gr-bubble .f{font-size:13px;color:#a9c9ef;margin-top:6px;line-height:1.45}
.gr .gr-bubble .live{font-size:12px;color:#7fe0ff;margin-top:6px;min-height:1em}
.gr .gr-tools{position:absolute;top:18px;left:calc(var(--rl) + 20px);display:flex;gap:6px}
.gr .gr-chip{border:1px solid rgba(60,170,255,.45);background:rgba(6,18,40,.6);color:#cfe6ff;border-radius:999px;padding:5px 11px;font:inherit;font-size:12px;cursor:pointer;backdrop-filter:blur(6px)}
.gr .gr-chip:hover{border-color:#4fc3ff;box-shadow:0 0 12px rgba(40,170,255,.45)}
.gr .gr-bar{position:absolute;left:var(--padx,calc(var(--rl) + (100% - var(--rl) - var(--rr)) / 2));bottom:22px;transform:translateX(-50%);width:min(720px,calc(100% - var(--rl) - var(--rr) - 40px));height:62px;display:flex;align-items:center;gap:10px;padding:0 10px 0 20px;border-radius:999px;background:rgba(5,16,36,.78);border:1.5px solid rgba(60,170,255,.7);box-shadow:0 0 22px rgba(30,140,255,.45),inset 0 0 14px rgba(30,140,255,.2);backdrop-filter:blur(8px)}
.gr .gr-bar input{flex:1;min-width:0;background:transparent;border:0;outline:0;color:#eaf4ff;font:inherit;font-size:15px}
.gr .gr-bar input::placeholder{color:#8fb3da}
.gr .gr-mic{width:66px;height:66px;flex:none;border-radius:50%;border:2px solid #39b6ff;background:radial-gradient(circle at 50% 40%,#0c3a78,#041026 70%);color:#dff3ff;display:grid;place-items:center;cursor:pointer;box-shadow:0 0 18px rgba(40,170,255,.7);margin-top:-6px}
.gr .gr-mic svg{width:28px;height:28px}
.gr .gr-mic.on{border-color:#6ff;box-shadow:0 0 28px rgba(80,240,255,.95);animation:grMic 1.6s ease-in-out infinite}
@keyframes grMic{0%,100%{box-shadow:0 0 18px rgba(80,240,255,.7)}50%{box-shadow:0 0 34px rgba(80,240,255,1)}}
.gr .gr-wave{width:150px;height:30px;flex:none;display:flex;align-items:center;gap:2px}
.gr .gr-wave i{flex:1;background:#3cc4ff;border-radius:2px;height:12%;box-shadow:0 0 6px #3cc4ff;transition:height .12s}
.gr .gr-wave{opacity:.35;transition:opacity .3s}.gr.live .gr-wave{opacity:1}
.gr .gr-send{width:42px;height:42px;flex:none;border-radius:50%;border:1.5px solid #39b6ff;background:transparent;color:#cfe9ff;display:grid;place-items:center;cursor:pointer}
.gr .gr-send:hover{background:rgba(57,182,255,.15)}
.gr .gr-send svg{width:20px;height:20px}
.gr.live .padring{animation-duration:1.7s;stroke:#a6f4ff}
.gr.live .padbase{opacity:1;filter:brightness(1.6)}
.gr .padbase{transition:opacity .4s,filter .4s;opacity:.85}
.gr.still .neon,.gr.still .twinkle,.gr.still .padring,.gr.still .screenglow,.gr.still .gr-mic.on{animation:none}
@media (max-width:720px){.gr .gr-wave{display:none}.gr .gr-bubble{max-width:60%}}
@media (max-width:1180px){.gr .gr-wave{width:90px}}
`;

  function el(tag, attrs, kids) {
    const e = document.createElementNS(NS, tag);
    for (const k in attrs || {}) e.setAttribute(k, attrs[k]);
    (kids || []).forEach(c => c && e.append(c));
    return e;
  }

  // ── The picture ────────────────────────────────────────────────────────────
  function defs() {
    return `<defs>
  <linearGradient id="grCeil" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#070b16"/><stop offset="1" stop-color="#0d1426"/></linearGradient>
  <linearGradient id="grBack" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#1a2848"/><stop offset=".55" stop-color="#1d2d52"/><stop offset="1" stop-color="#16223e"/></linearGradient>
  <radialGradient id="grBackLight" cx=".5" cy=".95" r=".75"><stop offset="0" stop-color="#2a6cff" stop-opacity=".35"/><stop offset="1" stop-color="#2a6cff" stop-opacity="0"/></radialGradient>
  <linearGradient id="grLeft" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="#05080f"/><stop offset="1" stop-color="#141d33"/></linearGradient>
  <linearGradient id="grFloor" gradientUnits="userSpaceOnUse" x1="0" y1="${BB}" x2="0" y2="900"><stop offset="0" stop-color="#121c33"/><stop offset=".45" stop-color="#0a1122"/><stop offset="1" stop-color="#050912"/></linearGradient>
  <radialGradient id="grFloorShine" cx=".55" cy=".05" r=".7"><stop offset="0" stop-color="#3d7dff" stop-opacity=".28"/><stop offset="1" stop-color="#3d7dff" stop-opacity="0"/></radialGradient>
  <linearGradient id="grSky" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#050c22"/><stop offset=".6" stop-color="#0d2a6b"/><stop offset="1" stop-color="#1a4bb0"/></linearGradient>
  <linearGradient id="grBldg" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#0d1a3a"/><stop offset="1" stop-color="#07102a"/></linearGradient>
  <linearGradient id="grCurtain" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="#5d76a8"/><stop offset=".2" stop-color="#93abd9"/><stop offset=".4" stop-color="#4f679a"/><stop offset=".6" stop-color="#8aa3d4"/><stop offset=".8" stop-color="#46608f"/><stop offset="1" stop-color="#7b95c8"/></linearGradient>
  <linearGradient id="grWarm" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#ffcf8a" stop-opacity=".85"/><stop offset="1" stop-color="#ffb35c" stop-opacity="0"/></linearGradient>
  <radialGradient id="grGalaxy" cx=".55" cy=".45" r=".6"><stop offset="0" stop-color="#cfe9ff"/><stop offset=".12" stop-color="#5fb4ff"/><stop offset=".4" stop-color="#1b3f9e"/><stop offset="1" stop-color="#050a26"/></radialGradient>
  <radialGradient id="grGlobe" cx=".4" cy=".35" r=".7"><stop offset="0" stop-color="#e6f7ff"/><stop offset=".35" stop-color="#5ec8ff"/><stop offset="1" stop-color="#0a2c6a"/></radialGradient>
  <radialGradient id="grPad" cx=".5" cy=".5" r=".5"><stop offset="0" stop-color="#7fe8ff" stop-opacity=".55"/><stop offset=".55" stop-color="#2a9cff" stop-opacity=".22"/><stop offset="1" stop-color="#2a9cff" stop-opacity="0"/></radialGradient>
  <linearGradient id="grBeam" x1="0" y1="1" x2="0" y2="0"><stop offset="0" stop-color="#9ff3ff" stop-opacity=".85"/><stop offset="1" stop-color="#3cc4ff" stop-opacity="0"/></linearGradient>
  <linearGradient id="grLeaf" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#3f8f3a"/><stop offset="1" stop-color="#16461d"/></linearGradient>
  <linearGradient id="grPot" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="#9aa6b8"/><stop offset=".45" stop-color="#e8eef6"/><stop offset="1" stop-color="#7d8798"/></linearGradient>
  <linearGradient id="grDesk" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#2b3550"/><stop offset="1" stop-color="#121a2c"/></linearGradient>
  <pattern id="grRugDots" width="6" height="6" patternUnits="userSpaceOnUse"><rect width="6" height="6" fill="#141b2c"/><circle cx="1.5" cy="1.5" r="1" fill="#1d2740"/><circle cx="4.5" cy="4.2" r=".8" fill="#0e1424"/></pattern>
  <radialGradient id="grWash" cx=".5" cy="0" r="1"><stop offset="0" stop-color="#9fc4ff" stop-opacity=".30"/><stop offset=".55" stop-color="#5b8cff" stop-opacity=".08"/><stop offset="1" stop-color="#5b8cff" stop-opacity="0"/></radialGradient>
  <linearGradient id="grFade" x1="0" y1="0" x2="0" y2="1"><stop offset="0" stop-color="#fff" stop-opacity=".55"/><stop offset="1" stop-color="#fff" stop-opacity="0"/></linearGradient>
  <mask id="grReflMask"><rect x="0" y="${BB}" width="${W}" height="${900 - BB}" fill="url(#grFade)"/></mask>
  <filter id="grGlow" x="-50%" y="-50%" width="200%" height="200%"><feGaussianBlur stdDeviation="5" result="b"/><feMerge><feMergeNode in="b"/><feMergeNode in="b"/><feMergeNode in="SourceGraphic"/></feMerge></filter>
  <filter id="grSoft" x="-30%" y="-30%" width="160%" height="160%"><feGaussianBlur stdDeviation="10"/></filter>
  <filter id="grBlur3"><feGaussianBlur stdDeviation="3"/></filter>
  <clipPath id="grGlass"><polygon points="${P([[1262, rightY(1262, 0) + 6], [XR, rightY(XR, 0)], [XR, rightY(XR, 1)], [1262, rightY(1262, 1) - 4]])}"/></clipPath>
</defs>`;
  }

  function architecture() {
    const s = [];
    // Ceiling, walls, floor.
    s.push(`<rect x="${XL}" y="-300" width="${XR - XL}" height="1600" fill="#060a14"/>`);
    s.push(`<polygon points="${P([[XL, leftY(XL, 0)], [XR, rightY(XR, 0)], [BR, BT], [BL, BT]])}" fill="url(#grCeil)"/>`);
    s.push(`<polygon points="${P([[XL, leftY(XL, 0)], [BL, BT], [BL, BB], [XL, leftY(XL, 1)]])}" fill="url(#grLeft)"/>`);
    s.push(`<rect x="${BL}" y="${BT}" width="${BR - BL}" height="${BB - BT}" fill="url(#grBack)"/>`);
    s.push(`<rect x="${BL}" y="${BT}" width="${BR - BL}" height="${BB - BT}" fill="url(#grBackLight)"/>`);
    // A faint panel on the back wall, and the light of the downlights washing down it.
    s.push(`<rect x="${BL + 40}" y="${BT + 22}" width="${BR - BL - 80}" height="${BB - BT - 40}" fill="none" stroke="#2a3c68" stroke-width="1.2" opacity=".55"/>`);
    [700, 1003].forEach(x => s.push(`<ellipse cx="${x}" cy="${BT}" rx="150" ry="330" fill="url(#grWash)"/>`));
    s.push(`<polygon points="${P([[380, leftY(380, 0) + 6], [440, leftY(440, .55)], [320, leftY(320, .55)]])}" fill="#9fc4ff" opacity=".05"/>`);
    s.push(`<polygon points="${P([[BR, BT], [XR, rightY(XR, 0)], [XR, rightY(XR, 1)], [BR, BB]])}" fill="#0a1226"/>`);
    s.push(`<polygon points="${P([[XL, leftY(XL, 1)], [BL, BB], [BR, BB], [XR, rightY(XR, 1)], [XR, 1300], [XL, 1300]])}" fill="url(#grFloor)"/>`);
    s.push(`<polygon points="${P([[0, 900], [BL, BB], [BR, BB], [W, 900]])}" fill="url(#grFloorShine)"/>`);
    // Floor tiles: lines towards the far wall, and rows getting wider closer to us.
    const tiles = [];
    for (let i = -6; i <= 9; i++) { const x0 = BL + (i * (BR - BL)) / 4; const x1 = 885 + (x0 - 885) * 3.1; tiles.push(`M${x0.toFixed(0)},${BB} L${x1.toFixed(0)},900`); }
    [668, 692, 724, 768, 828, 900].forEach(y => tiles.push(`M${XL},${y} L${XR},${y}`));
    s.push(`<path d="${tiles.join(' ')}" stroke="#2b3d66" stroke-width="1" opacity=".28" fill="none"/>`);
    // Marble veins in the polished floor.
    const vr = rng(23), veins = [];
    for (let i = 0; i < 14; i++) {
      let x = vr() * W, y = BB + 20 + vr() * 230; let d = `M${x.toFixed(0)},${y.toFixed(0)}`;
      for (let k = 0; k < 5; k++) { x += 20 + vr() * 50; y += (vr() - .4) * 14; d += ` L${x.toFixed(0)},${y.toFixed(0)}`; }
      veins.push(d);
    }
    s.push(`<path d="${veins.join(' ')}" stroke="#7a8db8" stroke-width=".8" opacity=".22" fill="none"/>`);
    // Ceiling cove and its neon.
    s.push(`<polygon points="${P([[455, -20], [520, 70], [1190, 70], [1260, -20]])}" fill="#0a1020"/>`);
    s.push(`<g class="neon" filter="url(#grGlow)"><path d="M455,-20 L520,70 L1190,70 L1260,-20" stroke="#3ab8ff" stroke-width="5" fill="none"/></g>`);
    // Downlights.
    [[380, 96], [700, 104], [1003, 104]].forEach(([x, y]) => s.push(`<ellipse cx="${x}" cy="${y}" rx="14" ry="4" fill="#fff" opacity=".9" filter="url(#grBlur3)"/><ellipse cx="${x}" cy="${y}" rx="9" ry="2.4" fill="#fff"/>`));
    // A wall clock above the pad: the time and the date, lit like the neon.
    s.push(`<g class="gr-clock" text-anchor="middle">
  <text class="gr-time" x="${PAD.x}" y="214" font-size="58" font-weight="200" fill="#3ab8ff" opacity=".55" filter="url(#grBlur3)" letter-spacing="3"></text>
  <text class="gr-time" x="${PAD.x}" y="214" font-size="58" font-weight="200" fill="#e9f6ff" letter-spacing="3"></text>
  <path d="M${PAD.x - 70},232 L${PAD.x + 70},232" stroke="#3ab8ff" stroke-width="1.5" opacity=".7" filter="url(#grBlur3)"/>
  <path d="M${PAD.x - 70},232 L${PAD.x + 70},232" stroke="#8fdcff" stroke-width=".8" opacity=".8"/>
  <text class="gr-date" x="${PAD.x}" y="254" font-size="13" font-weight="600" fill="#8fc3f2" letter-spacing="4"></text>
</g>`);
    return s.join('');
  }

  function backNeon() {
    return `<g class="neon" filter="url(#grGlow)">
  <path d="M${BL},${BB + 4} L${BR + 30},${BB + 4}" stroke="#36c2ff" stroke-width="6"/>
  <path d="M${BR + 4},${BT + 8} L${BR + 4},${BB}" stroke="#2f8fff" stroke-width="3" opacity=".7"/>
  <path d="M${BR + 30},${BB + 4} L${XR},${BB + 4 + (XR - BR - 30) * .29}" stroke="#36c2ff" stroke-width="5"/>
  <path d="M${XL},982 L${BL - 30},${BB + 30}" stroke="#2f8fff" stroke-width="3" opacity=".6"/>
</g>
<g opacity=".35" filter="url(#grSoft)"><rect x="${BL}" y="${BB + 8}" width="${BR - BL + 30}" height="40" fill="#2fa8ff"/></g>`;
  }

  function city() {
    const r = rng(7), s = [];
    s.push(`<rect x="1250" y="-200" width="${XR - 1240}" height="1300" fill="url(#grSky)"/>`);
    // Two rows of buildings, the far one dimmer.
    for (let row = 0; row < 2; row++) {
      let x = 1252;
      while (x < XR) {
        const w = 18 + r() * (row ? 46 : 34), top = (row ? 300 : 160) + r() * (row ? 260 : 300);
        s.push(`<rect x="${x.toFixed(0)}" y="${top.toFixed(0)}" width="${w.toFixed(0)}" height="${(900 - top).toFixed(0)}" fill="url(#grBldg)" opacity="${row ? 1 : .75}"/>`);
        for (let wy = top + 8; wy < 880; wy += 9) for (let wx = x + 3; wx < x + w - 4; wx += 6) {
          if (r() < 0.32) s.push(`<rect x="${wx.toFixed(0)}" y="${wy.toFixed(0)}" width="2.4" height="3" fill="${r() < .75 ? '#7fc4ff' : '#ffe2a8'}" opacity="${(.35 + r() * .6).toFixed(2)}"${r() < .07 ? ' class="twinkle"' : ''}/>`);
        }
        if (!row && w > 40) s.push(`<rect x="${(x + w / 2 - 1).toFixed(0)}" y="${(top - 40).toFixed(0)}" width="2" height="40" fill="#7fc4ff" opacity=".8"/>`);
        x += w + 4 + r() * 10;
      }
    }
    // City glow on the low horizon.
    s.push(`<rect x="1250" y="560" width="${XR - 1250}" height="200" fill="#2f7dff" opacity=".18" filter="url(#grSoft)"/>`);
    return s.join('');
  }

  function windowWall() {
    const s = [];
    s.push(`<g clip-path="url(#grGlass)"><g class="gr-par" data-depth="0.25">${city()}</g></g>`);
    // Glass sheen and the window frames.
    s.push(`<polygon points="${P([[1262, rightY(1262, 0) + 6], [XR, rightY(XR, 0)], [XR, rightY(XR, 1)], [1262, rightY(1262, 1) - 4]])}" fill="#7fb6ff" opacity=".06"/>`);
    [1262, 1345, 1470, 1640, 1860].forEach(x => s.push(`<path d="M${x},${rightY(x, 0)} L${x},${rightY(x, 1)}" stroke="#05091a" stroke-width="${x === 1262 ? 8 : 6}"/>`));
    s.push(`<path d="M1262,${rightY(1262, .5)} L${XR},${rightY(XR, .5)}" stroke="#05091a" stroke-width="3" opacity=".6"/>`);
    // Curtain on the wall beside the glass.
    const cx0 = 1186, cx1 = 1258;
    s.push(`<polygon points="${P([[cx0, rightY(cx0, 0) + 4], [cx1, rightY(cx1, 0) + 6], [cx1, rightY(cx1, 1) - 6], [cx0, rightY(cx0, 1) - 4]])}" fill="url(#grCurtain)" opacity=".85"/>`);
    return s.join('');
  }

  function leftWall() {
    const s = [];
    // Vertical slats by the back corner and beside the shelves.
    const slats = [];
    for (let x = 506; x < 598; x += 9) slats.push(`M${x},${leftY(x, 0) + 4} L${x},${leftY(x, 1) - 4}`);
    for (let x = 252; x < 300; x += 8) slats.push(`M${x},${leftY(x, .05)} L${x},${leftY(x, .83)}`);
    s.push(`<path d="${slats.join(' ')}" stroke="#1d2a47" stroke-width="5" opacity=".9"/>`);
    s.push(`<path d="${slats.join(' ')}" stroke="#2c3e66" stroke-width="1" opacity=".7" transform="translate(-2,0)"/>`);
    // Shelf niche with warm light.
    const x0 = 306, x1 = 500;
    s.push(`<polygon points="${P([[x0, leftY(x0, .07)], [x1, leftY(x1, .07)], [x1, leftY(x1, .73)], [x0, leftY(x0, .73)]])}" fill="#0b111f"/>`);
    return s.join('');
  }

  function shelves() {
    const s = [], x0 = 312, x1 = 498;
    [.24, .43, .62].forEach((f, i) => {
      const a = leftY(x0, f), b = leftY(x1, f);
      s.push(`<polygon points="${P([[x0, a], [x1, b], [x1, b + 7], [x0, a + 8]])}" fill="#2a3653"/>`);
      s.push(`<polygon points="${P([[x0, a + 8], [x1, b + 7], [x1, b + 60], [x0, a + 70]])}" fill="url(#grWarm)" opacity=".55"/>`);
      s.push(`<path d="M${x0},${a + 8} L${x1},${b + 7}" stroke="#ffd59a" stroke-width="2" filter="url(#grBlur3)"/>`);
    });
    // Books, statuettes, globes.
    const by = leftY(330, .43);
    [[330, 22, '#e9ecf2'], [338, 26, '#2d3e66'], [345, 24, '#cfd6e4'], [352, 28, '#1a2440'], [359, 22, '#f2f4f8']].forEach(([x, h, c]) =>
      s.push(`<rect x="${x}" y="${(by - h).toFixed(0)}" width="6" height="${h}" fill="${c}"/>`));
    const sy = leftY(400, .24);
    s.push(`<rect x="335" y="${(sy - 6).toFixed(0)}" width="44" height="6" fill="#dfe5ef"/><rect x="338" y="${(sy - 12).toFixed(0)}" width="38" height="6" fill="#3b5fb0"/>`);
    s.push(`<circle cx="358" cy="${(sy - 30).toFixed(0)}" r="15" fill="url(#grGlobe)" opacity=".9"/>`);
    s.push(`<path d="M398,${(by - 4).toFixed(0)} q4,-26 10,-30 q6,4 8,30 z" fill="#c8973d"/>`);
    const gy = leftY(445, .62);
    s.push(`<circle cx="446" cy="${(gy - 22).toFixed(0)}" r="21" fill="url(#grGlobe)" filter="url(#grGlow)" class="screenglow"/><rect x="434" y="${(gy - 4).toFixed(0)}" width="24" height="5" fill="#2b3a5e"/>`);
    // A hanging plant on the top shelf.
    const py = leftY(462, .24);
    const leaves = [];
    for (let i = 0; i < 16; i++) { const a = -2.4 + i * 0.32, l = 18 + (i % 4) * 9; leaves.push(`<ellipse cx="${(462 + Math.cos(a) * l).toFixed(1)}" cy="${(py - 14 + Math.sin(a) * l * .8 + (i % 3) * 14).toFixed(1)}" rx="9" ry="4" transform="rotate(${(a * 57).toFixed(0)} ${(462 + Math.cos(a) * l).toFixed(1)} ${(py - 14 + Math.sin(a) * l * .8 + (i % 3) * 14).toFixed(1)})" fill="url(#grLeaf)"/>`); }
    s.push(leaves.join(''));
    return s.join('');
  }

  function desk() {
    const s = [];
    // Counter along the left wall.
    s.push(`<polygon points="232,590 566,566 584,578 252,612" fill="#3a4766"/>`);
    s.push(`<polygon points="252,612 584,578 584,676 252,744" fill="url(#grDesk)"/>`);
    s.push(`<path d="M252,640 L584,600 M252,676 L584,630 M418,594 L418,710" stroke="#0b1222" stroke-width="2" opacity=".8"/>`);
    s.push(`<g class="neon" filter="url(#grGlow)"><path d="M252,744 L584,676" stroke="#3ab8ff" stroke-width="3.5"/><path d="M566,566 L584,578 L584,676" stroke="#3ab8ff" stroke-width="2.5" opacity=".8"/></g>`);
    // Two monitors with a galaxy on them.
    s.push(`<rect x="296" y="574" width="10" height="16" fill="#1a2234"/><rect x="278" y="588" width="46" height="5" fill="#1a2234"/>`);
    s.push(`<polygon points="236,432 356,456 356,574 236,562" fill="#0b1020" stroke="#202a40" stroke-width="3"/>`);
    s.push(`<polygon class="screenglow" points="242,440 350,462 350,566 242,556" fill="url(#grGalaxy)"/>`);
    s.push(`<polygon points="362,458 410,466 410,572 362,574" fill="#0b1020" stroke="#202a40" stroke-width="3"/>`);
    s.push(`<polygon class="screenglow" points="366,464 405,471 405,566 366,568" fill="url(#grGalaxy)" opacity=".85"/>`);
    s.push(`<circle cx="388" cy="548" r="15" fill="url(#grGlobe)" filter="url(#grGlow)"/>`);
    s.push(`<path d="M440,562 l6,-46 l8,8 l-2,-22 l10,16 l4,44 z" fill="#1e2638" stroke="#c49a54" stroke-width="1"/>`);
    return s.join('');
  }

  function plant(cx, base, scale, seed) {
    const r = rng(seed), s = [];
    const pw = 70 * scale, ph = 92 * scale;
    // Fronds first, then the pot in front of them.
    for (let i = 0; i < 15; i++) {
      const a = -Math.PI * (0.08 + 0.84 * (i / 14)) + (r() - .5) * .25;
      const len = (95 + r() * 75) * scale;
      const tx = cx + Math.cos(a) * len, ty = base - ph + Math.sin(a) * len * 1.05;
      const mx = cx + Math.cos(a) * len * .5 + (r() - .5) * 20 * scale, my = base - ph + Math.sin(a) * len * .55 - 18 * scale;
      s.push(`<path d="M${cx},${base - ph} Q${mx.toFixed(1)},${my.toFixed(1)} ${tx.toFixed(1)},${ty.toFixed(1)}" stroke="#2f6d2e" stroke-width="${(2.2 * scale).toFixed(1)}" fill="none"/>`);
      for (let k = 0; k < 9; k++) {
        const t = .25 + k * .085, qx = (1 - t) * (1 - t) * cx + 2 * (1 - t) * t * mx + t * t * tx, qy = (1 - t) * (1 - t) * (base - ph) + 2 * (1 - t) * t * my + t * t * ty;
        const l = (22 - k * 1.6) * scale, d = a + 1.35;
        s.push(`<path d="M${qx.toFixed(1)},${qy.toFixed(1)} l${(Math.cos(d) * l).toFixed(1)},${(Math.sin(d) * l + 8 * scale).toFixed(1)} M${qx.toFixed(1)},${qy.toFixed(1)} l${(-Math.cos(d) * l).toFixed(1)},${(-Math.sin(d) * l + 8 * scale).toFixed(1)}" stroke="url(#grLeaf)" stroke-width="${(3.4 * scale).toFixed(1)}" stroke-linecap="round"/>`);
      }
    }
    s.push(`<path d="M${cx - pw / 2},${base - ph} L${cx + pw / 2},${base - ph} L${cx + pw * .42},${base} L${cx - pw * .42},${base} Z" fill="url(#grPot)"/>`);
    s.push(`<ellipse cx="${cx}" cy="${base - ph}" rx="${pw / 2}" ry="${6 * scale}" fill="#1b1f27"/>`);
    s.push(`<ellipse cx="${cx}" cy="${base + 4}" rx="${pw * .6}" ry="${7 * scale}" fill="#3cc4ff" opacity=".35" filter="url(#grBlur3)"/>`);
    return s.join('');
  }

  function sideTable() {
    return `<polygon points="1196,606 1310,598 1310,606 1196,614" fill="#2a3552"/>
<path d="M1206,614 L1206,690 M1300,606 L1300,684 M1248,610 L1248,690" stroke="#c8cfdc" stroke-width="3" opacity=".7"/>
<g class="neon" filter="url(#grGlow)"><path d="M1196,614 L1310,606" stroke="#3ab8ff" stroke-width="3"/></g>
<rect x="1236" y="590" width="46" height="9" fill="#141a2a"/>`;
  }

  // The polished floor mirrors the neon, the pots and the city light, fading with distance.
  function reflections() {
    const s = [];
    s.push(`<rect x="${BL - 20}" y="${BB + 6}" width="${BR - BL + 60}" height="120" fill="#36c2ff" opacity=".22" filter="url(#grSoft)" mask="url(#grReflMask)"/>`);
    [[610, 690, .82], [1376, 694, .62]].forEach(([cx, base, sc]) => {
      s.push(`<rect x="${cx - 30 * sc}" y="${base + 4}" width="${60 * sc}" height="${80 * sc}" fill="#dfe7f2" opacity=".13" filter="url(#grBlur3)"/>`);
    });
    s.push(`<polygon points="${P([[1262, rightY(1262, 1) + 4], [XR, rightY(XR, 1)], [XR, 1000], [1200, 1000]])}" fill="#3d7dff" opacity=".12" filter="url(#grSoft)"/>`);
    s.push(`<path d="M252,760 L584,692" stroke="#3ab8ff" stroke-width="6" opacity=".18" filter="url(#grSoft)"/>`);
    return s.join('');
  }

  function rug() {
    return `<polygon points="560,752 1460,752 1695,1000 325,1000" fill="url(#grRugDots)"/>
<polygon points="560,752 1460,752 1695,1000 325,1000" fill="#0a0f1c" opacity=".35"/>
<path d="M560,752 L1460,752" stroke="#3ab8ff" stroke-width="1" opacity=".35"/>`;
  }

  function pad() {
    return `<g>
  <ellipse class="padbase" cx="${PAD.x}" cy="${PAD.y}" rx="210" ry="40" fill="url(#grPad)"/>
  <ellipse class="padring" cx="${PAD.x}" cy="${PAD.y}" rx="170" ry="32" fill="none" stroke="#7fe8ff" stroke-width="2"/>
  <ellipse class="padring b" cx="${PAD.x}" cy="${PAD.y}" rx="170" ry="32" fill="none" stroke="#3cc4ff" stroke-width="2"/>
  <ellipse class="padring c" cx="${PAD.x}" cy="${PAD.y}" rx="170" ry="32" fill="none" stroke="#7fe8ff" stroke-width="1.5"/>
  <g class="portal"><ellipse cx="${PAD.x}" cy="${PAD.y}" rx="150" ry="30" fill="none" stroke="#bff6ff" stroke-width="5" filter="url(#grGlow)"/><ellipse cx="${PAD.x}" cy="${PAD.y}" rx="110" ry="21" fill="#7fe8ff" opacity=".45" filter="url(#grSoft)"/></g>
  <rect class="beam" x="${PAD.x - 110}" y="${PAD.y - 470}" width="220" height="470" fill="url(#grBeam)" filter="url(#grSoft)"/>
</g>`;
  }

  // Places in the room that open a part of Ghost. Each one: id, label, what it opens, the
  // shape it covers (in picture pixels) and where its label floats.
  const SPOTS = [
    { id: 'chat', label: 'Chat', go: 'chat', shape: 'polygon', attrs: { points: '232,428 414,462 414,580 232,566' }, tag: [372, 606] },
    { id: 'memory', label: 'Memory', go: 'memory', shape: 'polygon', attrs: { points: P([[312, leftY(312, .3)], [498, leftY(498, .3)], [498, leftY(498, .45)], [312, leftY(312, .45)]]) }, tag: [405, leftY(405, .3) - 10] },
    { id: 'skills', label: 'Skills', go: 'skills', shape: 'polygon', attrs: { points: P([[312, leftY(312, .09)], [498, leftY(498, .09)], [498, leftY(498, .25)], [312, leftY(312, .25)]]) }, tag: [405, leftY(405, .09) - 8] },
    { id: 'plugins', label: 'Plugins', go: 'mcp', shape: 'circle', attrs: { cx: 446, cy: leftY(445, .62) - 22, r: 30 }, tag: [446, leftY(445, .62) - 62] },
    { id: 'tasks', label: 'Tasks', go: 'tasks', shape: 'rect', attrs: { x: PAD.x - 110, y: 150, width: 220, height: 116, rx: 14 }, tag: [PAD.x, 288] },
    { id: 'health', label: 'Health', go: 'health', shape: 'rect', attrs: { x: 560, y: 470, width: 120, height: 220 }, tag: [612, 462] },
    { id: 'settings', label: 'Settings', go: 'settings', shape: 'polygon', attrs: { points: '1196,590 1310,582 1310,690 1196,696' }, tag: [1253, 572] },
  ];

  function spots() {
    return SPOTS.map(s => {
      const g = el('g', { class: 'hot', tabindex: '0', role: 'button', 'aria-label': 'Open ' + s.label, 'data-go': s.go, 'data-spot': s.id });
      g.append(el(s.shape, Object.assign({ fill: 'transparent', stroke: 'none' }, s.attrs)));
      g.append(el(s.shape, Object.assign({ class: 'hl', fill: '#3cc4ff', 'fill-opacity': '.10', stroke: '#6fd6ff', 'stroke-width': '2', filter: 'url(#grGlow)' }, s.attrs)));
      const [tx, ty] = s.tag, w = s.label.length * 8.6 + 26;
      const tag = el('g', { class: 'tag' });
      tag.append(el('rect', { x: tx - w / 2, y: ty - 15, width: w, height: 26, rx: 13, fill: 'rgba(6,18,40,.85)', stroke: '#4fc3ff', 'stroke-width': '1.2' }));
      const t = el('text', { x: tx, y: ty + 3, 'text-anchor': 'middle', fill: '#dff1ff', 'font-size': '14', 'font-weight': '600' });
      t.textContent = s.label;
      tag.append(t);
      const badge = el('text', { x: tx + w / 2 + 6, y: ty + 3, fill: '#7fe8ff', 'font-size': '13', 'font-weight': '700', 'data-badge': s.id });
      tag.append(badge);
      g.append(tag);
      return g;
    });
  }

  const ICON = {
    mic: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"><rect x="9" y="3" width="6" height="11" rx="3"/><path d="M5.5 11a6.5 6.5 0 0013 0M12 17.5V21"/></svg>',
    send: '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M5 12h13M13 6l6 6-6 6"/></svg>',
  };

  // ── Mounting ───────────────────────────────────────────────────────────────
  let current = null; // the mounted room, for setCharacter

  function mount(host, api) {
    if (!document.getElementById('gr-css')) {
      const st = document.createElement('style'); st.id = 'gr-css'; st.textContent = css; document.head.append(st);
    }
    const root = document.createElement('div');
    root.className = 'gr';
    const still = api.reducedMotion ? api.reducedMotion() : matchMedia('(prefers-reduced-motion: reduce)').matches;
    if (still) root.classList.add('still');

    const svg = document.createElementNS(NS, 'svg');
    svg.setAttribute('class', 'gr-scene');
    svg.setAttribute('viewBox', `0 0 ${W} ${H}`);
    svg.setAttribute('preserveAspectRatio', 'xMidYMid slice');
    svg.setAttribute('viewBox', `${PAD.x - 800} 0 ${W} ${H}`);
    svg.setAttribute('role', 'img');
    svg.setAttribute('aria-label', "Ghost's room");
    svg.innerHTML = defs()
      + architecture()
      + windowWall()
      + `<g class="gr-par" data-depth="0.45">${leftWall()}${shelves()}</g>`
      + backNeon()
      + reflections()
      + rug()
      + `<g class="gr-par" data-depth="0.55">${desk()}${sideTable()}${plant(1376, 694, .62, 11)}</g>`
      + `<g class="gr-par" data-depth="0.7">${plant(610, 690, .82, 3)}</g>`
      + pad()
      + `<foreignObject x="${PAD.x - 190}" y="${PAD.y - 470}" width="380" height="480"><div xmlns="http://www.w3.org/1999/xhtml" class="gr-stage"></div></foreignObject>`;
    const hot = el('g', { class: 'gr-spots' });
    spots().forEach(g => hot.append(g));
    svg.append(hot);
    root.append(svg);

    // Greeting bubble: what Ghost would say, and what is going on.
    const bubble = document.createElement('div');
    bubble.className = 'gr-bubble';
    bubble.innerHTML = '<b></b><div class="t"></div><div class="f"></div><div class="live"></div>';
    // A page that shows its own panel there (the conversation) turns the bubble off.
    if (api.bubble !== false) root.append(bubble);
    if (api.panel) root.append(api.panel);

    // Small chips: show all places, back to the classic Home, character.
    const tools = document.createElement('div');
    tools.className = 'gr-tools';
    const chip = (label, title, on) => { const b = document.createElement('button'); b.type = 'button'; b.className = 'gr-chip'; b.textContent = label; b.title = title; b.onclick = on; tools.append(b); return b; };
    chip('Show places', 'Show what each part of the room opens', () => root.classList.toggle('show-tags'));
    chip('Character', 'Put a character (picture or transparent video) in the room', () => pickCharacter(api));
    chip('Classic Home', 'Back to the old Home dashboard (you can switch again any time)', () => api.useClassic());
    root.append(tools);

    // The talk bar: type and send to Chat, or talk with the mic.
    const bar = document.createElement('div');
    bar.className = 'gr-bar';
    const input = document.createElement('input');
    input.placeholder = 'Message Ghost, or tap the mic';
    input.setAttribute('aria-label', 'Message Ghost');
    const mic = document.createElement('button');
    mic.type = 'button'; mic.className = 'gr-mic'; mic.innerHTML = ICON.mic;
    const wave = document.createElement('div');
    wave.className = 'gr-wave'; wave.setAttribute('aria-hidden', 'true');
    for (let i = 0; i < 24; i++) wave.append(document.createElement('i'));
    const send = document.createElement('button');
    send.type = 'button'; send.className = 'gr-send'; send.innerHTML = ICON.send; send.title = 'Send to Ghost'; send.setAttribute('aria-label', 'Send to Ghost');
    bar.append(input, mic, wave, send);
    root.append(bar);

    const submit = () => { const t = input.value.trim(); if (!t) { input.focus(); return; } input.value = ''; api.ask(t); };
    input.addEventListener('keydown', e => { if (e.key === 'Enter' && !e.isComposing) { e.preventDefault(); submit(); } });
    send.onclick = submit;
    mic.onclick = () => { api.toggleLive(); setTimeout(sync, 60); };

    // Places open their page.
    hot.addEventListener('click', e => { const g = e.target.closest('.hot'); if (g) api.go(g.dataset.go); });
    hot.addEventListener('keydown', e => { const g = e.target.closest('.hot'); if (g && (e.key === 'Enter' || e.key === ' ')) { e.preventDefault(); api.go(g.dataset.go); } });

    // Depth: furniture moves a little with the mouse, more the nearer it is.
    const layers = [...svg.querySelectorAll('.gr-par')];
    let raf = 0, mx = 0, my = 0;
    const onMove = e => {
      if (still) return;
      const r = root.getBoundingClientRect();
      mx = ((e.clientX - r.left) / r.width - .5) * 2; my = ((e.clientY - r.top) / r.height - .5) * 2;
      if (!raf) raf = requestAnimationFrame(() => { raf = 0; layers.forEach(l => { const d = +l.dataset.depth; l.style.transform = `translate(${(-mx * 10 * d).toFixed(1)}px,${(-my * 5 * d).toFixed(1)}px)`; }); });
    };
    root.addEventListener('mousemove', onMove);

    // Framing: the pad goes a little right of the middle of the open space (so the shelves on
    // the left wall stay in view), and the talk bar sits right under it. Redone whenever the
    // window or the sidebar changes size.
    let frame = '';
    const probe = document.createElement('div');
    probe.setAttribute('aria-hidden', 'true');
    probe.style.cssText = 'position:absolute;top:0;height:0;visibility:hidden;pointer-events:none;left:var(--rl);width:var(--rr)';
    root.append(probe);
    function layout() {
      const r = root.getBoundingClientRect();
      if (!r.width || !r.height) return;
      // --rl/--rr may be calc() or clamp(), so they are measured, not parsed.
      const rl = probe.offsetLeft, rr = probe.offsetWidth;
      const key = [r.width, r.height, rl, rr].map(Math.round).join(',');
      if (key === frame) return;
      frame = key;
      const w = r.width, h = r.height, open = Math.max(200, w - rl - rr);
      const cx = rl + open / 2 + Math.min(60, open * .05);
      const s = Math.max(h / 920, cx / (PAD.x - XL), (w - cx) / (XR - PAD.x));
      const ox = cx - PAD.x * s, oy = (h - 900 * s) * .6;
      svg.setAttribute('viewBox', [-ox / s, -oy / s, w / s, h / s].map(v => v.toFixed(1)).join(' '));
      root.style.setProperty('--padx', cx.toFixed(0) + 'px');
    }

    // The wall clock.
    const timeEls = [...svg.querySelectorAll('.gr-time')], dateEl = svg.querySelector('.gr-date');
    let shown = '';
    function clock() {
      const d = new Date();
      const tm = d.toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
      if (tm === shown) return;
      shown = tm;
      timeEls.forEach(e => { e.textContent = tm; });
      dateEl.textContent = d.toLocaleDateString([], { weekday: 'long', day: 'numeric', month: 'long' }).toUpperCase();
    }

    // Live state, waveform and the words in the bubble.
    let t = 0;
    const bars = [...wave.children];
    function sync() {
      layout();
      clock();
      const live = api.liveState();
      root.classList.toggle('live', !!live.active);
      mic.classList.toggle('on', !!live.active);
      mic.title = live.active ? 'Stop the live voice session' : 'Start a live voice session';
      mic.setAttribute('aria-label', mic.title);
      mic.setAttribute('aria-pressed', String(!!live.active));
      bubble.querySelector('.live').textContent = live.active ? (live.status || 'Listening…') : '';
      t += 1;
      bars.forEach((b, i) => {
        const h = live.active && !still ? 18 + Math.abs(Math.sin(t * .55 + i * .7) * Math.cos(t * .21 + i * .33)) * 80 : 10 + Math.abs(Math.sin(i * .9)) * 14;
        b.style.height = h.toFixed(0) + '%';
      });
    }
    const timer = setInterval(sync, 140);
    sync();

    function update() {
      const d = api.data() || {};
      const facts = [];
      if (d.tasks_running) facts.push(d.tasks_running + ' running');
      if (d.tasks_open) facts.push(d.tasks_open + ' open tasks');
      if (d.turns_today != null) facts.push(d.turns_today + (d.turns_today === 1 ? ' request' : ' requests') + ' today');
      if (d.memories != null) facts.push(d.memories + ' things remembered');
      bubble.querySelector('b').textContent = (api.greeting() || 'Hello') + '!';
      bubble.querySelector('.t').textContent = 'Main yahin hoon. Batao, kya karna hai?';
      bubble.querySelector('.f').textContent = facts.join(' · ');
      const badge = id => svg.querySelector(`[data-badge="${id}"]`);
      badge('tasks').textContent = d.tasks_running ? String(d.tasks_running) : (d.tasks_open ? String(d.tasks_open) : '');
      badge('memory').textContent = d.memories ? String(d.memories) : '';
      badge('skills').textContent = d.skills ? String(d.skills) : '';
      badge('plugins').textContent = d.mcp_tools ? String(d.mcp_tools) : '';
    }
    update();

    const stage = svg.querySelector('.gr-stage');
    current = { root, stage };
    const saved = loadCharacter();
    if (saved) showCharacter(saved, false);

    host.replaceChildren(root);
    requestAnimationFrame(layout);
    // Stops timers when the page is left (app.html calls it on navigation).
    const off = () => { clearInterval(timer); cancelAnimationFrame(raf); root.removeEventListener('mousemove', onMove); if (current && current.root === root) current = null; };
    return { update, unmount: off, element: root };
  }

  // ── Character slot ─────────────────────────────────────────────────────────
  function loadCharacter() { try { return JSON.parse(localStorage.getItem(CHAR_KEY) || 'null'); } catch (e) { return null; } }
  function saveCharacter(c) { try { if (c) localStorage.setItem(CHAR_KEY, JSON.stringify(c)); else localStorage.removeItem(CHAR_KEY); return true; } catch (e) { return false; } }

  function showCharacter(c, arrive) {
    if (!current) return;
    const { root, stage } = current;
    let node;
    if (c.kind === 'video') { node = document.createElement('video'); node.autoplay = true; node.loop = true; node.muted = true; node.playsInline = true; }
    else node = document.createElement('img');
    node.src = c.src; node.alt = 'Character';
    stage.replaceChildren(node);
    if (arrive && !root.classList.contains('still')) {
      root.classList.remove('spawning'); void root.offsetWidth; root.classList.add('spawning');
      setTimeout(() => root.classList.remove('spawning'), 2700);
    }
  }

  function setCharacter(c, keep) {
    if (!c || !c.src) return false;
    const kind = c.kind || (/\.(webm|mp4)(\?|$)|^data:video/i.test(c.src) ? 'video' : 'image');
    const ch = { src: c.src, kind };
    showCharacter(ch, true);
    return keep === false ? true : saveCharacter(ch);
  }

  function clearCharacter() { saveCharacter(null); if (current) current.stage.replaceChildren(); }

  function pickCharacter(api) {
    const f = document.createElement('input');
    f.type = 'file'; f.accept = 'image/png,image/webp,image/gif,video/webm,video/mp4';
    f.onchange = () => {
      const file = f.files && f.files[0]; if (!file) return;
      const kind = file.type.startsWith('video') ? 'video' : 'image';
      if (file.size > 6 * 1024 * 1024) {
        // Too big to keep between starts: shown now only.
        setCharacter({ src: URL.createObjectURL(file), kind }, false);
        api.toast('Character shown. It is over 6 MB, so it is not kept after Ghost restarts.');
        return;
      }
      const r = new FileReader();
      r.onload = () => { const kept = setCharacter({ src: r.result, kind }); api.toast(kept ? 'Character placed in the room.' : 'Character shown, but it could not be saved.'); };
      r.readAsDataURL(file);
    };
    f.click();
  }

  window.GhostRoom = { mount, setCharacter, clearCharacter, spots: SPOTS.map(s => ({ id: s.id, label: s.label, opens: s.go })) };
})();
