// A single clock drives both the ASCII paths and the example's task states.
const demo = document.querySelector('.run');
const canvas = demo.querySelector('canvas');
const context = canvas.getContext('2d');
const agents = Array.from(demo.querySelectorAll('.agents button'));
const roles = agents.map(button => button.querySelector('span').textContent);
const toggle = demo.querySelector('.toggle');
const trace = demo.querySelector('.trace code');
const japanese = document.documentElement.lang === 'ja';
const examples = [
  ['checkout.ts', '+ if (submitting) return;'],
  ['npm test -- checkout', 'PASS  checkout.test.ts  (8/8)'],
  ['git diff -- checkout.ts', japanese ? 'レビュー完了 · 二重送信の防止を確認' : 'Approved · duplicate orders blocked'],
];
const motion = matchMedia('(prefers-reduced-motion: reduce)');
const phase = 4000;
const duration = phase * agents.length;
const cycle = duration + 2000; // Hold the completed review before the next request.
let time = motion.matches ? duration : 0;
let playing = !motion.matches;
let visible = false;
let frame;
let previous;
let lastDraw = -Infinity;

// The pointer bends the necks toward the nearest agent. Scrolling sends a
// wave along all three paths without changing the selected task or clock.
const diagram = demo.querySelector('.diagram');
let pointer = null;
let scrollWave = 0;
const attention = agents.map(() => 0);

diagram.addEventListener('pointermove', event => {
  if (event.pointerType === 'touch' || motion.matches) return;
  const bounds = diagram.getBoundingClientRect();
  pointer = (event.clientY - bounds.top) / bounds.height;
});
diagram.addEventListener('pointerleave', () => { pointer = null; });

function updatePose() {
  const bounds = diagram.getBoundingClientRect();
  const target = Math.min(1, Math.max(0, 0.5 - bounds.top / innerHeight));
  scrollWave += (target - scrollWave) * .2;
  for (let lane = 0; lane < agents.length; lane++) {
    const distance = pointer === null ? 1 : Math.abs(pointer * agents.length - lane - .5);
    const focus = Math.max(0, 1 - distance * 1.6);
    attention[lane] += (focus - attention[lane]) * .22;
  }
}

const head = [
  '    __..---===---..',
  ' .+#%%%@@%%%%#*+=--..',
  '##@@%%%#**+==+##%#**+-.',
  '%%###+:..@.::-=++#%##*=:',
  '##**+==------==++**#*=^/.',
  '+++===--..__________..-\'',
  ' :-=+**#%%#++==--..',
  '   .:-==+***++=-.',
];

function drawSerpent(lane, angle) {
  const progress = time / phase - lane;
  const active = progress >= 0 && progress < 1;
  const pulse = active ? progress * 1.5 : -1;
  const offset = lane - 1;
  const sway = Math.sin(angle * 5 + lane * 1.8);
  const reach = active && !motion.matches ? Math.sin(progress * Math.PI) ** 2 : 0;
  const focus = attention[lane];
  const xEnd = 344 + 17 * reach + 10 * focus;
  const yEnd = 202 + offset * 134 + 4 * sway;
  const shade = ' .:-=+*#%@';
  const silver = ['#474749','#59595d','#727275','#89898d','#a9a9ae','#c8c8cd','#e5e5e8','#fff'];

  // The necks share a tail and braid before splitting toward their agents.
  for (let column = 0; column <= 69; column++) {
    const t = column / 69;
    const split = t * t * (3 - 2 * t);
    const x = 6 + (xEnd - 6) * t;
    const wave = Math.sin(2.4 * Math.PI * t + lane * 2 + angle * 2 + scrollWave * 5);
    const y = 202 + (yEnd - 202) * split + Math.sin(Math.PI * t) * (wave * (32 + 9 * focus) + offset * 33);
    const radius = 2 + 21 * Math.sin(t * 2.35) + 4 * t;
    const distance = Math.abs(pulse - t);
    const crest = Math.abs(scrollWave * 2 - .4 - t) < .055;
    for (let row = -4; row <= 4; row++) {
      const depth = row * 6 / radius;
      if (Math.abs(depth) > 1) continue;
      const scale = Math.cos(column * 1.3 + row * 2.2 - angle * 3);
      const brightness = .52 - .3 * depth + scale * .15 + .12 * Math.cos(column * .2 + row);
      const level = Math.max(0, Math.min(7, Math.round(7 * brightness + focus * 2)));
      context.fillStyle = distance < .085 ? '#ff5841' : crest ? '#fff' : silver[level];
      context.fillText(shade[level + 2], x, y + row * 6);
    }
  }

  context.save();
  context.translate(xEnd - 8, yEnd - 22);
  context.rotate(sway * .04 - focus * .08);
  for (const [row, line] of head.entries()) {
    for (let column = 0; column < line.length; column++) {
      const glyph = line[column];
      if (glyph === ' ') continue;
      const eye = row === 3 && glyph === '@';
      context.fillStyle = eye ? '#ff4e36' : row < 4 ? '#fcfcfc' : '#aaaab0';
      context.fillText(glyph, column * 5, row * 7 + (row > 5 ? 4 * reach : 0));
    }
  }
  context.restore();
  context.fillStyle = active ? '#ff654e' : '#69696e';
  for (let x = xEnd + 122; x < 493; x += 9) context.fillText('·', x, yEnd);
  if (active) context.fillText('>', 488, yEnd);
}

function draw() {
  context.clearRect(0, 0, 501, 407);
  context.font = 'bold 9px monospace';
  context.textBaseline = 'middle';
  // Whole turns keep the heads, necks and scales continuous across the loop.
  const angle = motion.matches ? 0 : time / cycle * 2 * Math.PI;
  for (let lane = 0; lane < agents.length; lane++) drawSerpent(lane, angle);
  const index = Math.min(agents.length - 1, Math.floor(time / phase));
  const fraction = time / phase - index;
  const line = examples[index][fraction < .48 ? 0 : 1];
  const reveal = Math.min(1, (fraction < .48 ? fraction : fraction - .48) * 5);
  const message = !motion.matches && fraction < .94
    ? line.slice(0, Math.ceil(line.length * reveal)) : line;
  if (trace.textContent !== message) trace.textContent = message;
  agents.forEach((button, index) => {
    const progress = time / phase - index;
    const done = progress >= .68;
    const active = progress >= 0 && progress < 1;
    if (active) button.setAttribute('aria-current', 'step');
    else button.removeAttribute('aria-current');
    button.toggleAttribute('data-done', done);
    const label = button.querySelector('span');
    const next = done ? button.dataset.result : active ? button.dataset.running : roles[index];
    if (label.textContent !== next) label.textContent = next;
  });
}

function tick(now) {
  if (previous !== undefined) time = (time + now - previous) % cycle;
  previous = now;
  if (now - lastDraw >= 32) {
    if (!motion.matches) updatePose();
    draw();
    lastDraw = now;
  }
  frame = requestAnimationFrame(tick);
}

function sync() {
  cancelAnimationFrame(frame);
  previous = undefined;
  toggle.textContent = playing ? 'Ⅱ' : '▶';
  toggle.setAttribute('aria-label', playing ? toggle.dataset.stop : toggle.dataset.play);
  draw();
  if (playing && visible && !document.hidden) frame = requestAnimationFrame(tick);
}

function seek(value, autoplay) {
  time = value;
  playing = autoplay;
  sync();
}

toggle.onclick = () => seek(motion.matches && time === duration ? 0 : time, !playing);
agents.forEach((button, index) => {
  button.onclick = () => seek(phase * (index + .72), false);
});
motion.onchange = () => {
  pointer = null;
  scrollWave = 0;
  attention.fill(0);
  seek(motion.matches ? duration : 0, !motion.matches);
};
document.addEventListener('visibilitychange', sync);
new IntersectionObserver(([entry]) => {
  visible = entry.isIntersecting;
  sync();
}).observe(demo);
new ResizeObserver(() => {
  const scale = Math.min(3, Math.max(2, devicePixelRatio)) * canvas.clientWidth / 500;
  canvas.width = Math.round(500 * scale);
  canvas.height = Math.round(406 * scale);
  context.setTransform(scale, 0, 0, scale, 0, 0);
  draw();
}).observe(canvas);
trace.parentElement.hidden = false;
toggle.hidden = false;
sync();
