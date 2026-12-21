
'use strict';
/*QR-START*/
const QR = (() => {
  // Минимальный генератор QR: byte-mode, коррекция L, версии 1–9 (до 230 байт). Одноблочные/равноблочные таблицы.
  const EC = {1:[19,7,1],2:[34,10,1],3:[55,15,1],4:[80,20,1],5:[108,26,1],6:[136,18,2],7:[156,20,2],8:[194,24,2],9:[232,30,2]};
  const AL = {1:[],2:[6,18],3:[6,22],4:[6,26],5:[6,30],6:[6,34],7:[6,22,38],8:[6,24,42],9:[6,26,46]};
  const EXP = new Array(512), LOG = new Array(256);
  let x = 1;
  for (let i = 0; i < 255; i++) { EXP[i] = x; LOG[x] = i; x <<= 1; if (x & 256) x ^= 0x11d; }
  for (let i = 255; i < 512; i++) EXP[i] = EXP[i - 255];
  const mul = (a, b) => (a && b) ? EXP[LOG[a] + LOG[b]] : 0;
  function rsGen(n) {
    let g = [1];
    for (let i = 0; i < n; i++) {
      const ng = new Array(g.length + 1).fill(0);
      for (let j = 0; j < g.length; j++) { ng[j] ^= g[j]; ng[j + 1] ^= mul(g[j], EXP[i]); }
      g = ng;
    }
    return g;
  }
  function rsRem(data, n) {
    const g = rsGen(n), res = new Array(n).fill(0);
    for (const b of data) {
      const f = b ^ res.shift(); res.push(0);
      for (let i = 0; i < n; i++) res[i] ^= mul(g[i + 1], f);
    }
    return res;
  }
  function formatBits(mask) { // уровень L = 01
    const d = (1 << 3) | mask; let r = d;
    for (let i = 0; i < 10; i++) r = (r << 1) ^ ((r >>> 9) * 0x537);
    return ((d << 10) | r) ^ 0x5412;
  }
  function versionBits(v) {
    let r = v;
    for (let i = 0; i < 12; i++) r = (r << 1) ^ ((r >>> 11) * 0x1F25);
    return (v << 12) | r;
  }
  const MASKS = [
    (x, y) => (x + y) % 2 === 0, (x, y) => y % 2 === 0, (x, y) => x % 3 === 0, (x, y) => (x + y) % 3 === 0,
    (x, y) => (Math.floor(x / 3) + Math.floor(y / 2)) % 2 === 0, (x, y) => (x * y) % 2 + (x * y) % 3 === 0,
    (x, y) => ((x * y) % 2 + (x * y) % 3) % 2 === 0, (x, y) => ((x + y) % 2 + (x * y) % 3) % 2 === 0
  ];
  function penalty(m) {
    const n = m.length; let p = 0, dark = 0;
    for (let y = 0; y < n; y++) {
      let run = 1;
      for (let x = 0; x < n; x++) {
        if (m[y][x]) dark++;
        if (x > 0 && m[y][x] === m[y][x - 1]) { run++; if (run === 5) p += 3; else if (run > 5) p++; } else run = 1;
      }
    }
    for (let x = 0; x < n; x++) {
      let run = 1;
      for (let y = 1; y < n; y++) {
        if (m[y][x] === m[y - 1][x]) { run++; if (run === 5) p += 3; else if (run > 5) p++; } else run = 1;
      }
    }
    for (let y = 0; y < n - 1; y++) for (let x = 0; x < n - 1; x++) {
      const c = m[y][x];
      if (c === m[y][x + 1] && c === m[y + 1][x] && c === m[y + 1][x + 1]) p += 3;
    }
    p += Math.floor(Math.abs(dark * 100 / (n * n) - 50) / 5) * 10;
    return p;
  }
  function make(text) {
    const bytes = Array.from(new TextEncoder().encode(text));
    let v = 1;
    while (v <= 9 && 4 + 8 + bytes.length * 8 > EC[v][0] * 8) v++;
    if (v > 9) throw new Error('QR: слишком длинные данные');
    const [dc, ecn, nb] = EC[v];
    const bits = [];
    const push = (val, len) => { for (let i = len - 1; i >= 0; i--) bits.push((val >>> i) & 1); };
    push(4, 4); push(bytes.length, 8); bytes.forEach(b => push(b, 8));
    push(0, Math.min(4, dc * 8 - bits.length));
    while (bits.length % 8) bits.push(0);
    const data = [];
    for (let i = 0; i < bits.length; i += 8) data.push(parseInt(bits.slice(i, i + 8).join(''), 2));
    for (let pad = 0xEC; data.length < dc; pad ^= 0xEC ^ 0x11) data.push(pad);
    const bl = dc / nb, blocks = [], ecs = [];
    for (let b = 0; b < nb; b++) { const d = data.slice(b * bl, (b + 1) * bl); blocks.push(d); ecs.push(rsRem(d, ecn)); }
    const cw = [];
    for (let i = 0; i < bl; i++) blocks.forEach(b => cw.push(b[i]));
    for (let i = 0; i < ecn; i++) ecs.forEach(e => cw.push(e[i]));
    const allBits = [];
    cw.forEach(c => { for (let i = 7; i >= 0; i--) allBits.push((c >>> i) & 1); });

    const size = 17 + 4 * v;
    const mk = () => Array.from({ length: size }, () => new Array(size).fill(false));
    const base = mk(), fn = mk();
    const set = (m, x, y, d) => { m[y][x] = d; fn[y][x] = true; };
    for (const [cx, cy] of [[3, 3], [size - 4, 3], [3, size - 4]]) {
      for (let dy = -4; dy <= 4; dy++) for (let dx = -4; dx <= 4; dx++) {
        const xx = cx + dx, yy = cy + dy;
        if (xx < 0 || yy < 0 || xx >= size || yy >= size) continue;
        const dist = Math.max(Math.abs(dx), Math.abs(dy));
        set(base, xx, yy, dist !== 2 && dist !== 4);
      }
    }
    for (let i = 0; i < size; i++) { set(base, 6, i, i % 2 === 0); set(base, i, 6, i % 2 === 0); }
    const ap = AL[v], last = ap.length - 1;
    for (let i = 0; i <= last; i++) for (let j = 0; j <= last; j++) {
      if ((i === 0 && j === 0) || (i === 0 && j === last) || (i === last && j === 0)) continue;
      for (let dy = -2; dy <= 2; dy++) for (let dx = -2; dx <= 2; dx++)
        set(base, ap[i] + dx, ap[j] + dy, Math.max(Math.abs(dx), Math.abs(dy)) !== 1);
    }
    if (v >= 7) {
      const vb = versionBits(v);
      for (let i = 0; i < 18; i++) {
        const bit = ((vb >>> i) & 1) === 1, a = size - 11 + (i % 3), b = Math.floor(i / 3);
        set(base, a, b, bit); set(base, b, a, bit);
      }
    }
    const drawFormat = (m, mask) => {
      const fb = formatBits(mask), bit = i => ((fb >>> i) & 1) === 1;
      for (let i = 0; i <= 5; i++) set(m, 8, i, bit(i));
      set(m, 8, 7, bit(6)); set(m, 8, 8, bit(7)); set(m, 7, 8, bit(8));
      for (let i = 9; i < 15; i++) set(m, 14 - i, 8, bit(i));
      for (let i = 0; i < 8; i++) set(m, size - 1 - i, 8, bit(i));
      for (let i = 8; i < 15; i++) set(m, 8, size - 15 + i, bit(i));
      set(m, 8, size - 8, true);
    };
    drawFormat(base, 0);
    let best = null, bestP = Infinity;
    for (let mask = 0; mask < 8; mask++) {
      const m = base.map(r => r.slice());
      let i = 0;
      for (let right = size - 1; right >= 1; right -= 2) {
        if (right === 6) right = 5;
        for (let vert = 0; vert < size; vert++) for (let j = 0; j < 2; j++) {
          const xx = right - j, upward = ((right + 1) & 2) === 0, yy = upward ? size - 1 - vert : vert;
          if (!fn[yy][xx] && i < allBits.length) { m[yy][xx] = allBits[i] === 1; i++; }
        }
      }
      for (let yy = 0; yy < size; yy++) for (let xx = 0; xx < size; xx++)
        if (!fn[yy][xx] && MASKS[mask](xx, yy)) m[yy][xx] = !m[yy][xx];
      drawFormat(m, mask);
      const p = penalty(m);
      if (p < bestP) { bestP = p; best = m; }
    }
    return best;
  }
  const cache = {};
  function svg(text, cls) {
    const m = cache[text] || (cache[text] = make(text)), n = m.length, q = 2;
    let d = '';
    for (let y = 0; y < n; y++) {
      let x = 0;
      while (x < n) {
        if (!m[y][x]) { x++; continue; }
        let s = x; while (x < n && m[y][x]) x++;
        d += `M${s + q} ${y + q}h${x - s}v1h-${x - s}z`;
      }
    }
    const t = text.replace(/"/g, '');
    return `<svg class="qr ${cls || ''}" viewBox="0 0 ${n + 2 * q} ${n + 2 * q}" shape-rendering="crispEdges" role="img" aria-label="QR-код: ${t}"><rect width="100%" height="100%" fill="#fff"/><path d="${d}" fill="#0d0f14"/></svg>`;
  }
  return { make, svg, formatBits, versionBits };
})();
/*QR-END*/

/* ===================== Константы и состояние ===================== */
const EM_DIV = 84.17, EM_MIN = 10.6;                 // ui/theme.slint: AdaptiveMetrics.em
const RES = {
  real:   { label: 'Реальное окно' },
  pc:     { label: 'ПК 1280×720', w: 1280, h: 720 },
  tv:     { label: 'ТВ 1920×1080 (масштаб)', w: 1920, h: 1080 },
  phone:  { label: 'Смартфон 390×844', w: 390, h: 844 },
  phoneL: { label: 'Смартфон альбом 844×390', w: 844, h: 390 }
};
const VARIANTS = { 1: 'Вариант 1 — Меню + панель', 2: 'Вариант 2 — Вкладки + карточки', 3: 'Вариант 3 — ТВ-фокус' };
const PLATFORMS = { pc: 'ПК (Windows)', android: 'Android (ТВ / Смартфон)' };
const VERSION = '0.7.0-alpha.4';
const URLS = {
  cubVerify: 'https://cub.red/add', cub: 'https://cub.red',
  kp: 'https://kinopoiskapiunofficial.tech', tmdb: 'https://www.themoviedb.org/settings/api',
  bot: 'https://t.me/Kinolampa_bot', gh: 'https://github.com/kusanagitsurugi/KinoLampa'
};

const S = {
  variant: 1, res: 'real', platform: 'pc', section: 'conn', view: 'nav',
  cub: 'out', cubCode: '', kpShow: false, tmdbShow: false,
  torr: { st: 'idle', msg: '' }, upd: { st: 'idle', p: 0 },
  modal: null, resetScroll: false, scroll: {},
  cfg: {
    timeout: 20, kp: 'a1b2c3d4-5e6f-4a7b-8c9d-0e1f2a3b4c5d', tmdb: '',
    torrUrl: 'http://127.0.0.1:8090', torrAuto: true,
    cache: 'ram', buf: 256, playerPc: 'mpv', ext: '', playerAn: 'ask',
    autoNext: true, subs: 'auto', thr: 90, seek: 10, lang: 'ru',
    quality: 'all', hide0: true, jac: '',
    log: 'info', autoReport: true
  }
};
const D = { w: 1280, h: 720, narrow: false, compact: false, tv: false };

const $ = s => document.querySelector(s);
const dev = $('#dev'), app = $('#app'), stage = $('#stage'), frame = $('#frame');
const esc = s => String(s).replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

/* ===================== Иконки ===================== */
const ICONS = {
  plug: '<path d="M9 2v6M15 2v6M6 8h12v3a6 6 0 0 1-6 6 6 6 0 0 1-6-6V8zM12 17v5"/>',
  play: '<circle cx="12" cy="12" r="9"/><path d="M10 8.5l6 3.5-6 3.5z"/>',
  search: '<circle cx="11" cy="11" r="7"/><path d="M20 20l-4-4"/>',
  pulse: '<path d="M3 12h4l2-6 4 12 2-6h6"/>',
  info: '<circle cx="12" cy="12" r="9"/><path d="M12 11v6M12 7.5v.01"/>',
  back: '<path d="M15 5l-7 7 7 7"/>',
  chev: '<path d="M9 5l7 7-7 7"/>',
  copy: '<rect x="9" y="9" width="11" height="11" rx="2"/><path d="M5 15V6a2 2 0 0 1 2-2h9"/>',
  eye: '<path d="M2 12s4-7 10-7 10 7 10 7-4 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/>',
  eyeoff: '<path d="M3 3l18 18M10.6 5.2A9.7 9.7 0 0 1 12 5c6 0 10 7 10 7a17 17 0 0 1-3.2 4M6.5 6.6C3.7 8.3 2 12 2 12s4 7 10 7c1.7 0 3.2-.4 4.5-1.1M9.9 9.9a3 3 0 0 0 4.2 4.2"/>',
  check: '<path d="M5 12.5l4.5 4.5L19 7.5"/>',
  ext: '<path d="M14 4h6v6M20 4l-9 9M18 14v5a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h5"/>',
  refresh: '<path d="M20 11a8 8 0 0 0-14-4L4 9M4 4v5h5M4 13a8 8 0 0 0 14 4l2-2M20 20v-5h-5"/>',
  download: '<path d="M12 4v11M7 11l5 5 5-5M5 20h14"/>',
  folder: '<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>',
  share: '<circle cx="6" cy="12" r="2.5"/><circle cx="17" cy="6" r="2.5"/><circle cx="17" cy="18" r="2.5"/><path d="M8.2 10.8l6.6-3.6M8.2 13.2l6.6 3.6"/>',
  trash: '<path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13M10 11v5M14 11v5"/>',
  send: '<path d="M21 3L10 14M21 3l-7 18-4-7-7-4z"/>',
  lock: '<rect x="5" y="11" width="14" height="9" rx="2"/><path d="M8 11V8a4 4 0 0 1 8 0v3"/>',
  x: '<path d="M6 6l12 12M18 6L6 18"/>',
  gear: '<circle cx="12" cy="12" r="3"/><path d="M12 2v3M12 19v3M2 12h3M19 12h3M4.9 4.9l2.1 2.1M17 17l2.1 2.1M4.9 19.1L7 17M17 7l2.1-2.1"/>',
  lamp: '<path d="M9 18h6M10 21h4M12 3a6 6 0 0 0-3.5 10.9c.6.5 1 1.2 1 2.1h5c0-.9.4-1.6 1-2.1A6 6 0 0 0 12 3z"/>',
  tg: '<path d="M21 4L3 11l6 2 2 6 3-4 5 4z"/>',
  gh: '<path d="M9 19c-4.3 1.4-4.3-2.5-6-3m12 5v-3.5c0-1 .1-1.4-.5-2 2.8-.3 5.5-1.4 5.5-6a4.6 4.6 0 0 0-1.3-3.2 4.2 4.2 0 0 0-.1-3.2s-1.1-.3-3.5 1.3a12 12 0 0 0-6.2 0C6.5 2.8 5.4 3.1 5.4 3.1a4.2 4.2 0 0 0-.1 3.2A4.6 4.6 0 0 0 4 9.5c0 4.6 2.7 5.7 5.5 6-.6.6-.6 1.2-.5 2V21"/>'
};
const icon = n => `<svg class="ic" viewBox="0 0 24 24" aria-hidden="true">${ICONS[n]}</svg>`;

/* ===================== Хелперы разметки ===================== */
const rowH = (label, desc, ctl, cls = '') =>
  `<div class="row ${cls}"><div class="txt"><div class="lb">${label}</div>${desc ? `<div class="ds">${desc}</div>` : ''}</div>${ctl ? `<div class="ctl">${ctl}</div>` : ''}</div>`;
const segCtl = (k, opts) =>
  `<div class="seg" role="radiogroup">${opts.map(([v, t]) =>
    `<button role="radio" aria-checked="${S.cfg[k] === v}" data-a="set" data-k="${k}" data-v="${v}">${t}</button>`).join('')}</div>`;
const segRow = (k, label, desc, opts) => rowH(label, desc, segCtl(k, opts));
const togRow = (k, label, desc) =>
  rowH(label, desc, `<button class="sw" role="switch" aria-checked="${!!S.cfg[k]}" aria-label="${esc(label)}" data-a="tog" data-k="${k}"></button>`);
const btnRow = (label, desc, ic, btnText, act, cls = '', k = '') =>
  rowH(label, desc, `<button class="btn ${cls}" data-a="${act}" data-k="${k}">${icon(ic)}${btnText}</button>`);
const inpRow = (k, label, desc, ph, extra = '') =>
  `<div class="row stack"><div class="lb">${label}</div>${desc ? `<div class="ds">${desc}</div>` : ''}<div class="ctl">${extra || `<input class="inp" data-in="${k}" value="${esc(S.cfg[k])}" placeholder="${esc(ph)}" spellcheck="false" autocomplete="off">`}</div></div>`;
const linkqr = (url, label, hint = 'Наведите камеру телефона') =>
  `<div class="lq"><div class="qrw">${QR.svg(url)}</div><div class="lqt"><div class="ds">${hint}</div><div class="url">${esc(label)}</div><button class="btn sm" data-a="open" data-v="${esc(url)}">${icon('ext')}Открыть</button></div></div>`;
function secretRow(k, flag, label, desc, ph) {
  const show = S[flag];
  const ctl = `<div class="ig"><input class="inp mono" type="${show ? 'text' : 'password'}" data-in="${k}" value="${esc(S.cfg[k])}" placeholder="${esc(ph)}" spellcheck="false" autocomplete="off"><button class="btn sm" data-a="show" data-k="${flag}" aria-pressed="${show}">${icon(show ? 'eyeoff' : 'eye')}${show ? 'Скрыть' : 'Показать'}</button></div>`;
  return inpRow(k, label, desc, ph, ctl);
}

/* ===================== Содержимое разделов ===================== */
function cubBody() {
  let h = '<div class="cubbox">';
  if (S.cub === 'out') {
    h += `<div class="top"><span class="chip"><i></i>Не подключено</span><span class="ds">Синхронизация закладок и истории через аккаунт CUB</span></div>
      <div class="btns"><button class="btn pri" data-a="cubLogin">${icon('lock')}Войти по коду</button></div>`;
  } else if (S.cub === 'code') {
    h += `<div class="top"><span class="chip acc"><span class="spin"></span>Ожидание подтверждения…</span></div>
      <div class="split"><div class="qrw big">${QR.svg(URLS.cubVerify)}</div>
      <div class="lqt"><div class="ds">1. Откройте <b>${URLS.cubVerify.replace('https://', '')}</b> (или отсканируйте QR)<br>2. Введите код:</div>
        <div class="cubcode"><span class="code">${esc(S.cubCode)}</span><button class="btn" data-a="copyCode">${icon('copy')}Копировать</button></div>
        <div class="btns"><button class="btn sm" data-a="cubDemo">${icon('check')}(демо) Подтвердить</button><button class="btn sm" data-a="cubCancel">Отмена</button></div></div></div>`;
  } else {
    h += `<div class="top"><span class="chip ok"><i></i>Подключено</span><span class="ds">Аккаунт: <b>demo@cub.red</b> · Premium до 12.2027</span></div>
      <div class="btns"><button class="btn dan" data-a="cubLogout">${icon('x')}Выйти</button></div>`;
  }
  h += '</div>';
  h += linkqr(URLS.cub, 'cub.red', 'Сайт CUB — регистрация и управление аккаунтом');
  return h;
}

function torrBody() {
  const t = S.torr;
  const res = t.st === 'idle' ? '' : `<div class="res ${t.st}">${t.st === 'wait' ? '<span class="spin"></span>' : icon(t.st === 'ok' ? 'check' : 'x')}${esc(t.msg)}</div>`;
  const ctl = `<div class="ig"><input class="inp mono" data-in="torrUrl" value="${esc(S.cfg.torrUrl)}" placeholder="http://127.0.0.1:8090" spellcheck="false" autocomplete="off"><button class="btn sm" data-a="torrCheck">${icon('refresh')}Проверить</button></div>${res}`;
  let h = inpRow('torrUrl', 'Адрес TorrServe', 'Локальный или удалённый сервер', '', ctl);
  if (S.platform === 'android') h += togRow('torrAuto', 'Запускать TorrServe при старте', 'Встроенный сервер поднимется вместе с приложением');
  return h;
}
function cacheBody() {
  const c = S.cfg;
  return segRow('cache', 'Режим кэша', 'Где хранить буфер торрент-потока',
      [['ram', 'RAM'], ['diskDel', 'Диск (удалять)'], ['diskKeep', 'Диск (сохранять)']]) +
    rowH('Размер буфера', 'Больше — плавнее на плохой раздаче',
      `<input type="range" min="64" max="2048" step="64" value="${c.buf}" data-in="buf" data-num data-bind-to="buf" aria-label="Размер буфера"><span class="rv" data-bind="buf">${c.buf} МБ</span>`);
}
function playerBody() {
  const c = S.cfg;
  if (S.platform === 'pc') {
    let h = segRow('playerPc', 'Видеоплеер', 'Встроенный libmpv или внешняя программа', [['mpv', 'Встроенный libmpv'], ['ext', 'Внешний']]);
    if (c.playerPc === 'ext') {
      const presets = [['VLC', 'C:\\Program Files\\VideoLAN\\VLC\\vlc.exe'], ['MPC-HC', 'C:\\Program Files\\MPC-HC\\mpc-hc64.exe'], ['PotPlayer', 'C:\\Program Files\\DAUM\\PotPlayer\\PotPlayerMini64.exe'], ['mpv', 'C:\\Tools\\mpv\\mpv.exe']];
      h += inpRow('ext', 'Путь к плееру', 'Или выберите пресет:', 'C:\\Program Files\\…\\player.exe') +
        `<div class="row" style="border-top:0;padding-top:0"><div class="presets">${presets.map(([n, p]) => `<button class="btn sm" data-a="preset" data-v="${esc(p)}">${n}</button>`).join('')}</div></div>`;
    }
    return h;
  }
  return segRow('playerAn', 'Видеоплеер', 'Какое приложение откроет видео', [['ask', 'Спрашивать'], ['just', 'Just Player'], ['vlc', 'VLC'], ['vimu', 'Vimu'], ['mx', 'MX Player'], ['kodi', 'Kodi']]);
}
function playbackBody() {
  return togRow('autoNext', 'Автопереход к следующей серии', 'Запускать следующую серию без вопросов') +
    segRow('subs', 'Субтитры', 'Поведение по умолчанию', [['off', 'Выкл'], ['auto', 'Авто'], ['always', 'Всегда']]) +
    segRow('thr', 'Считать просмотренным после', 'Порог для отметки «просмотрено»', [[85, '85%'], [90, '90%'], [95, '95%']]) +
    segRow('seek', 'Шаг перемотки', 'Для стрелок ← → и пульта', [[5, '5 с'], [10, '10 с'], [15, '15 с'], [30, '30 с']]) +
    segRow('lang', 'Язык озвучки', 'Предпочитаемая аудиодорожка', [['auto', 'Авто'], ['ru', 'Русский'], ['orig', 'Оригинал']]);
}

function aboutBody() {
  const u = S.upd, pc = S.platform === 'pc';
  const st = { idle: '', checking: '<span class="spin"></span>Проверяем обновления…', avail: `${icon('download')}Доступна версия <b>0.7.0-alpha.5</b>`,
    installing: `<span class="spin"></span>${pc ? 'Скачиваем' : 'Загружаем APK'}… <b data-bind="updp">${u.p}%</b>`, done: `${icon('check')}${pc ? 'Установлено. Перезапустите KinoLampa' : 'APK скачан — откроется установщик Android'}`,
    none: `${icon('check')}У вас последняя версия` }[u.st] || '';
  return `<div class="about"><div class="emb" id="emb">${icon('lamp')}</div>
      <div class="txt" style="flex:1 1 calc(var(--em)*12)"><div class="nm">KinoLampa</div><div class="ds">Версия <span class="vtag">${VERSION}</span> · ${pc ? 'Windows' : 'Android'} · автор kusanagitsurugi</div></div>
      <button class="btn sm" data-a="news">${icon('info')}Что нового</button></div>
    <div class="row stack"><div class="btns"><button class="btn" data-a="updCheck" ${u.st === 'checking' || u.st === 'installing' ? 'disabled' : ''}>${icon('refresh')}Проверить обновления</button>
      <button class="btn pri" data-a="updInstall" ${u.st === 'avail' ? '' : 'disabled'}>${icon('download')}Установить</button></div>
      ${st ? `<div class="res ${u.st === 'checking' || u.st === 'installing' ? 'wait' : 'ok'}" style="margin-top:.8em">${st}</div>` : ''}
      ${u.st === 'installing' ? `<div class="bar"><i data-bar style="width:${u.p}%"></i></div>` : ''}</div>`;
}
function contactsBody() {
  return `<div class="qrpair">${linkqr(URLS.bot, '@Kinolampa_bot', 'Telegram-бот — новости и поддержка')}${linkqr(URLS.gh, 'github.com/kusanagitsurugi/KinoLampa', 'Исходники и релизы')}</div>`;
}
function eggBody() {
  return `<div class="egg"><button class="emb" style="width:calc(var(--em)*3.6);height:calc(var(--em)*3.6);border-radius:50%!important" data-a="lamp" aria-label="Лампа">${icon('lamp')}</button>
    <div class="q" style="flex:1 1 calc(var(--em)*12)">«Ну ты это — пиши, если что»<small>— разработчик. Баг, идея или просто привет — бот ответит.</small></div>
    <button class="btn" data-a="open" data-v="${URLS.bot}">${icon('tg')}Написать</button></div>`;
}

function sections() {
  const pc = S.platform === 'pc';
  return [
    { id: 'conn', title: 'Подключения и API', short: 'Подключения', icon: 'plug', desc: 'CUB, Кинопоиск, TMDB, сеть', groups: [
      { t: 'CUB', wide: true, body: cubBody },
      { t: 'Кинопоиск API', body: () => secretRow('kp', 'kpShow', 'API-ключ', 'Токен kinopoiskapiunofficial.tech для рейтингов и описаний', 'xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx') + linkqr(URLS.kp, 'kinopoiskapiunofficial.tech', 'Здесь получают бесплатный ключ') },
      { t: 'TMDB API', body: () => secretRow('tmdb', 'tmdbShow', 'API-ключ (v3)', 'Постеры, актёры и подборки', 'Вставьте ключ TMDB') + linkqr(URLS.tmdb, 'themoviedb.org/settings/api', 'Ключ создаётся в настройках аккаунта TMDB') },
      { t: 'Сеть', body: () => segRow('timeout', 'Таймаут сети', 'Сколько ждать ответ серверов', [[10, '10 с'], [20, '20 с'], [30, '30 с'], [60, '60 с']]) }
    ] },
    { id: 'play', title: 'Торренты и плеер', short: 'Торренты и плеер', icon: 'play', desc: 'TorrServe, кэш, плеер, воспроизведение', groups: [
      { t: 'TorrServe', body: torrBody },
      ...(pc ? [{ t: 'Кэш', body: cacheBody }] : []),
      { t: 'Плеер', body: playerBody },
      { t: 'Воспроизведение', wide: true, body: playbackBody }
    ] },
    { id: 'search', title: 'Поиск', short: 'Поиск', icon: 'search', desc: 'Качество, фильтры, JacRed', groups: [
      { t: 'Фильтры', body: () => segRow('quality', 'Качество по умолчанию', 'Предвыбранный фильтр в результатах', [['all', 'Все'], ['4k', '4K'], ['1080', '1080p'], ['720', '720p']]) + togRow('hide0', 'Скрывать раздачи с 0 сидов', 'Без раздающих не запустятся') },
      { t: 'JacRed', body: () => `<div class="row"><div class="txt"><div class="ds" style="font-size:var(--fs-b)">${icon('refresh')}Серверы JacRed выбираются автоматически по пингу (отдельные кнопки серверов убраны).</div></div></div>` + inpRow('jac', 'Свой сервер JacRed', 'Необязательно. Оставьте пустым для автовыбора', 'https://jacred.example.com') }
    ] },
    { id: 'diag', title: 'Диагностика и сбои', short: 'Диагностика', icon: 'pulse', desc: 'Логи, отчёты о сбоях, история', groups: [
      { t: 'Логи и отчёты', body: () => segRow('log', 'Уровень логов', 'Debug пишет подробнее и быстрее растёт', [['info', 'Info'], ['debug', 'Debug']]) +
        togRow('autoReport', 'Автоотправка отчётов о сбоях', 'При падении приложение само отправит отчёт') +
        btnRow('Отправить отчёт разработчику', `${icon('lock')}Ключи и токены маскируются`, 'send', 'Отправить', 'report', 'pri') +
        (pc ? btnRow('Папка логов', 'Откроется в проводнике', 'folder', 'Открыть', 'logs') : btnRow('Поделиться логом', 'Отправить файл лога в мессенджер или почту', 'share', 'Поделиться', 'logs')) },
      { t: 'Данные', body: () => btnRow('Очистить историю', 'Удалит историю просмотров и поиска', 'trash', 'Очистить', 'clear', 'dan') }
    ] },
    { id: 'about', title: 'Обновления и О программе', short: 'О программе', icon: 'info', desc: `Версия ${VERSION}, обновления`, groups: [
      { t: 'KinoLampa', wide: true, body: aboutBody },
      { t: 'Связь', wide: true, body: contactsBody },
      { t: 'Пасхалка', wide: true, body: eggBody }
    ] }
  ];
}
const groupsHtml = sec => sec.groups.map(g => `<section class="grp ${g.wide ? 'wide' : ''}"><h3>${g.t}</h3>${g.body()}</section>`).join('');

/* ===================== Сборка экранов ===================== */
const backApplicable = () => (S.variant === 1 && D.narrow && S.view === 'detail') || (S.variant === 3 && S.view === 'detail');
function header(cur) {
  const back = backApplicable();
  const left = back ? `<button class="hb" data-a="back" aria-label="Назад">${icon('back')}<span>Назад</span></button>` : `<span class="hlogo">${icon('gear')}</span>`;
  const title = back ? cur.title : 'Настройки';
  const sub = back ? '' : `<div class="hs">KinoLampa · ${S.platform === 'pc' ? 'Windows' : 'Android'} · ${VERSION}</div>`;
  return `<header class="hdr">${left}<div class="ht"><h1>${title}</h1>${sub}</div>
    <div class="hr"><span class="hint">← ↑ ↓ → · Enter · Esc</span><button class="hb sq" data-a="close" aria-label="Закрыть">${icon('x')}</button></div></header>`;
}
function navItems(secs, list) {
  return secs.map(s => `<button class="ni" role="${list ? 'button' : 'tab'}" aria-selected="${s.id === S.section}" data-a="sec" data-v="${s.id}">
    <span class="ib">${icon(s.icon)}</span><span class="nt">${list ? s.title : s.short}${list ? `<span class="nd">${s.desc}</span>` : ''}</span><span class="cv">${icon('chev')}</span></button>`).join('');
}
function build() {
  const secs = sections();
  const cur = secs.find(s => s.id === S.section) || secs[0];
  let body = '';
  if (S.variant === 1) {
    if (D.narrow) {
      body = S.view === 'detail'
        ? `<main class="scroll" style="flex:1" data-sk="main"><div class="panel"><div class="stk">${groupsHtml(cur)}</div></div></main>`
        : `<nav class="scroll navlist" style="flex:1" data-home data-sk="nav" role="list">${navItems(secs, true)}</nav>`;
    } else {
      body = `<nav class="nav scroll" data-home data-sk="nav" role="tablist">${navItems(secs, false)}</nav>
        <main class="panel scroll" data-sk="main"><h2 class="sh">${cur.title}</h2><div class="stk">${groupsHtml(cur)}</div></main>`;
    }
  } else if (S.variant === 2) {
    body = `<div class="col"><div class="tabs" data-home role="tablist">${secs.map(s => `<button class="tab" role="tab" aria-selected="${s.id === S.section}" data-a="sec" data-v="${s.id}">${icon(s.icon)}${s.short}</button>`).join('')}</div>
      <div class="scroll" style="flex:1" data-sk="main"><div class="grid">${groupsHtml(cur)}</div></div></div>`;
  } else {
    if (S.view !== 'detail') {
      body = `<div class="scroll" style="flex:1" data-home data-sk="nav"><div class="tiles">${secs.map(s => `<button class="tile" data-a="sec" data-v="${s.id}"><span class="ib">${icon(s.icon)}</span><span><span class="tt">${s.title}</span><span class="td" style="display:block">${s.desc}</span></span></button>`).join('')}</div></div>`;
    } else {
      body = `<div class="col v3">${D.narrow ? '' : `<div class="strip" data-home role="tablist">${secs.map(s => `<button class="sti" role="tab" aria-selected="${s.id === S.section}" data-a="sec" data-v="${s.id}">${icon(s.icon)}${s.short}</button>`).join('')}</div>`}
        <div class="scroll" style="flex:1" data-sk="main"><div class="v3w">${groupsHtml(cur)}</div></div></div>`;
    }
  }
  const modal = S.modal ? modalHtml() : '';
  return header(cur) + `<div class="body">${body}</div>` + modal;
}
function modalHtml() {
  if (S.modal === 'news') return `<div class="modal-back" data-a="modalBg"><div class="modal" role="dialog" aria-modal="true"><h2>Что нового в <span class="vtag">${VERSION}</span></h2>
    <div class="mb"><ul><li>Новое окно «Настройки»: разделы, адаптив под ТВ, ПК и смартфон</li><li>Вход в CUB по коду с QR</li><li>Автовыбор серверов JacRed по пингу</li><li>Автоотправка отчётов о сбоях (ключи маскируются)</li><li>Исправления воспроизведения через внешние плееры на Android</li></ul>
    <div class="ds" style="margin-top:1em">Демонстрационный текст прототипа.</div></div>
    <div class="mf"><button class="btn pri" data-a="modalClose">Закрыть</button></div></div></div>`;
  return `<div class="modal-back" data-a="modalBg"><div class="modal" role="alertdialog" aria-modal="true"><h2>Очистить историю?</h2>
    <div class="mb">Будут удалены история просмотров и поисковые запросы. Закладки и настройки останутся.</div>
    <div class="mf"><button class="btn" data-a="modalClose">Отмена</button><button class="btn dan" data-a="clearOk">${icon('trash')}Очистить</button></div></div></div>`;
}

/* ===================== Рендер с сохранением фокуса/скролла ===================== */
const fkey = el => el ? [el.dataset.a, el.dataset.k, el.dataset.v, el.dataset.in].join('|') : '';
function render() {
  const ae = document.activeElement, inApp = app.contains(ae);
  const key = inApp ? fkey(ae) : '', caret = inApp && ae.tagName === 'INPUT' && ae.type !== 'range' ? [ae.selectionStart, ae.selectionEnd] : null;
  app.querySelectorAll('[data-sk]').forEach(e => { S.scroll[e.dataset.sk] = e.scrollTop; });
  app.innerHTML = build();
  app.querySelectorAll('[data-sk]').forEach(e => { e.scrollTop = S.resetScroll ? 0 : (S.scroll[e.dataset.sk] || 0); });
  S.resetScroll = false;
  if (S.modal) {
    const m = app.querySelector('.modal');
    if (m && !(inApp && m.contains(ae))) (m.querySelector('.pri,.dan') || m.querySelector('button')).focus();
  } else if (key && key !== '|||') {
    const t = [...app.querySelectorAll('[data-a],[data-in]')].find(e => fkey(e) === key);
    if (t) { t.focus({ preventScroll: true }); if (caret && t.setSelectionRange) try { t.setSelectionRange(caret[0], caret[1]); } catch (_) {} }
  }
}

/* ===================== Тосты ===================== */
function toast(msg, ic = 'check') {
  const el = document.createElement('div');
  el.className = 'toast'; el.innerHTML = `${icon(ic)}<span>${esc(msg)}</span>`;
  $('#toasts').appendChild(el);
  setTimeout(() => el.classList.add('out'), 2200);
  setTimeout(() => el.remove(), 2550);
}

/* ===================== Действия ===================== */
const parseV = v => /^-?\d+$/.test(v) ? Number(v) : v;
const timers = {};
function randCode() { const a = 'ABCDEFGHJKLMNPQRSTUVWXYZ23456789'; const r = n => Array.from({ length: n }, () => a[Math.floor(Math.random() * a.length)]).join(''); return r(4) + '-' + r(4); }
const ACTIONS = {
  sec(el) { S.section = el.dataset.v; S.view = 'detail'; S.resetScroll = true; },
  back() { S.view = 'nav'; S.resetScroll = true; },
  close() { toast('Окно настроек закрыто (демо)', 'x'); return false; },
  set(el) { S.cfg[el.dataset.k] = parseV(el.dataset.v); },
  tog(el) { S.cfg[el.dataset.k] = !S.cfg[el.dataset.k]; },
  show(el) { S[el.dataset.k] = !S[el.dataset.k]; },
  open(el) { toast('Откроется в браузере: ' + el.dataset.v, 'ext'); return false; },
  preset(el) { S.cfg.ext = el.dataset.v; },
  cubLogin() { S.cub = 'code'; S.cubCode = randCode(); },
  cubCancel() { S.cub = 'out'; },
  cubDemo() { S.cub = 'in'; toast('CUB подключён (демо)'); },
  cubLogout() { S.cub = 'out'; toast('Вы вышли из CUB'); },
  copyCode() {
    const txt = S.cubCode;
    const done = () => toast('Код скопирован: ' + txt, 'copy');
    try { navigator.clipboard.writeText(txt).then(done, done); } catch (_) { done(); }
    return false;
  },
  torrCheck() {
    const url = S.cfg.torrUrl.trim();
    S.torr = { st: 'wait', msg: 'Проверяем соединение…' };
    clearTimeout(timers.torr);
    timers.torr = setTimeout(() => {
      S.torr = /^https?:\/\/[^\s/]+/i.test(url) ? { st: 'ok', msg: 'TorrServe доступен · MatriX.136 · 42 мс' } : { st: 'err', msg: 'Не удалось подключиться: проверьте адрес (http://host:port)' };
      render();
    }, 900);
  },
  news() { S.modal = 'news'; },
  clear() { S.modal = 'clear'; },
  clearOk() { S.modal = null; toast('История очищена'); },
  modalClose() { S.modal = null; },
  modalBg(el, e) { if (e.target !== el) return 'skip'; S.modal = null; },
  report() { toast('Отчёт отправлен · ключи и токены замаскированы', 'send'); return false; },
  logs() { toast(S.platform === 'pc' ? 'Открываю папку логов…' : 'Открываю меню «Поделиться»…', 'folder'); return false; },
  lamp() { const e = $('#emb'); toast('Лампа мигнула. Мы на связи 🙂', 'lamp'); const x = e || document.querySelector('.egg .emb'); if (x) { x.classList.remove('flick'); void x.offsetWidth; x.classList.add('flick'); } return false; },
  updCheck() {
    S.upd = { st: 'checking', p: 0 }; clearTimeout(timers.upd);
    timers.upd = setTimeout(() => { S.upd = { st: 'avail', p: 0 }; render(); }, 1200);
  },
  updInstall() {
    S.upd = { st: 'installing', p: 0 }; clearInterval(timers.inst);
    timers.inst = setInterval(() => {
      S.upd.p = Math.min(100, S.upd.p + 4 + Math.floor(Math.random() * 6));
      if (S.upd.p >= 100) { clearInterval(timers.inst); S.upd = { st: 'done', p: 100 }; render(); return; }
      const b = app.querySelector('[data-bar]'), t = app.querySelector('[data-bind="updp"]');
      if (b) b.style.width = S.upd.p + '%'; if (t) t.textContent = S.upd.p + '%';
    }, 120);
  }
};
dev.addEventListener('click', e => {
  const el = e.target.closest('[data-a]');
  if (!el || !dev.contains(el)) return;
  const fn = ACTIONS[el.dataset.a];
  if (!fn) return;
  if (fn(el, e) === 'skip') return;
  render();
});
dev.addEventListener('input', e => {
  const t = e.target, k = t.dataset.in;
  if (!k) return;
  if (t.hasAttribute('data-num')) {
    S.cfg[k] = Number(t.value);
    const b = app.querySelector(`[data-bind="${k}"]`); if (b) b.textContent = t.value + ' МБ';
  } else S.cfg[k] = t.value;
});

/* ===================== Клавиатура / пульт (стрелки, Enter, Esc) ===================== */
function navDir(dir) {
  const root = S.modal ? app.querySelector('.modal') : app;
  const els = [...root.querySelectorAll('button:not(:disabled),input')].filter(e => e.offsetParent !== null && e.getClientRects().length);
  if (!els.length) return;
  const cur = document.activeElement;
  if (!els.includes(cur)) { els[0].focus(); return; }
  const c = cur.getBoundingClientRect(), cx = c.left + c.width / 2, cy = c.top + c.height / 2;
  let best = null, bs = Infinity;
  for (const e of els) {
    if (e === cur) continue;
    const r = e.getBoundingClientRect(), x = r.left + r.width / 2, y = r.top + r.height / 2, dx = x - cx, dy = y - cy;
    let p, s, ov;
    if (dir === 'ArrowRight') { if (dx <= 1) continue; p = dx; s = Math.abs(dy); ov = r.top < c.bottom && r.bottom > c.top; }
    else if (dir === 'ArrowLeft') { if (dx >= -1) continue; p = -dx; s = Math.abs(dy); ov = r.top < c.bottom && r.bottom > c.top; }
    else if (dir === 'ArrowDown') { if (dy <= 1) continue; p = dy; s = Math.abs(dx); ov = r.left < c.right && r.right > c.left; }
    else { if (dy >= -1) continue; p = -dy; s = Math.abs(dx); ov = r.left < c.right && r.right > c.left; }
    const score = p + s * (ov ? 0.6 : 3);
    if (score < bs) { bs = score; best = e; }
  }
  if (best) { best.focus({ preventScroll: true }); best.scrollIntoView({ block: 'nearest', inline: 'nearest' }); }
}
function goBack() {
  if (S.modal) { S.modal = null; render(); return; }
  if (backApplicable()) { S.view = 'nav'; S.resetScroll = true; render(); return; }
  const home = app.querySelector('[data-home]');
  if (home && !home.contains(document.activeElement)) {
    const sel = home.querySelector('[aria-selected="true"]') || home.querySelector('button');
    if (sel) { sel.focus(); sel.scrollIntoView({ block: 'nearest' }); return; }
  }
  toast('Окно настроек закрыто (демо)', 'x');
}
document.addEventListener('keydown', e => {
  if (e.target.closest && e.target.closest('#panel')) return;
  if (e.altKey || e.ctrlKey || e.metaKey) return;
  const k = e.key, t = e.target;
  if (k.startsWith('Arrow')) {
    const horiz = k === 'ArrowLeft' || k === 'ArrowRight';
    if (horiz && t.tagName === 'INPUT') return;          // каретка / ползунок
    e.preventDefault(); navDir(k);
  } else if (k === 'Escape') { e.preventDefault(); goBack(); }
});

/* ===================== Панель превью и расчётный layout ===================== */
function buildPanel() {
  const mk = (g, map, get) => $(`[data-g="${g}"]`).innerHTML = Object.entries(map).map(([v, l]) =>
    `<button data-g="${g}" data-v="${v}" class="${String(get()) === v ? 'on' : ''}">${typeof l === 'string' ? l : l.label}</button>`).join('');
  mk('variant', VARIANTS, () => S.variant); mk('res', RES, () => S.res); mk('platform', PLATFORMS, () => S.platform);
}
$('#panel').addEventListener('click', e => {
  const b = e.target.closest('button[data-g]'); if (!b) return;
  const g = b.dataset.g, v = b.dataset.v;
  if (g === 'variant') { S.variant = Number(v); S.view = 'nav'; S.resetScroll = true; }
  else if (g === 'res') S.res = v;
  else if (g === 'platform') { S.platform = v; S.torr = { st: 'idle', msg: '' }; }
  buildPanel(); syncUrl(); layout(true);
});
$('#hide').onclick = () => { $('#panel').hidden = true; $('#show').hidden = false; layout(); };
$('#show').onclick = () => { $('#panel').hidden = false; $('#show').hidden = true; layout(); };
function syncUrl() { try { history.replaceState(null, '', `#v=${S.variant}&r=${S.res}&p=${S.platform}`); } catch (_) {} }

let lastKey = '';
function layout(force) {
  let w, h, s = 1;
  if (S.res === 'real') { w = Math.max(1, Math.floor(stage.clientWidth)); h = Math.max(1, Math.floor(stage.clientHeight)); }
  else {
    w = RES[S.res].w; h = RES[S.res].h;
    const pad = 16; s = Math.min(1, (stage.clientWidth - pad * 2) / w, (stage.clientHeight - pad * 2) / h);
    if (!(s > 0.05)) s = 0.05;
  }
  const em = Math.max(w / EM_DIV, EM_MIN);                 // em = max(w/84.17, 10.6)
  const compact = w < 700 || h < 520;                      // isCompact
  const narrow = w < 700, tv = w >= 1600;
  frame.style.width = w * s + 'px'; frame.style.height = h * s + 'px';
  frame.className = S.res === 'real' ? '' : (S.res.startsWith('phone') ? 'fixed phone' : 'fixed');
  dev.style.width = w + 'px'; dev.style.height = h + 'px'; dev.style.transform = s === 1 ? '' : `scale(${s})`;
  dev.style.setProperty('--em', em + 'px');
  dev.dataset.compact = compact; dev.dataset.narrow = narrow; dev.dataset.tv = tv;
  Object.assign(D, { w, h, narrow, compact, tv });
  $('#info').textContent = `${w}×${h} · scale ${s.toFixed(2)} · em ${em.toFixed(2)}px · isCompact ${compact ? 'да' : 'нет'}${narrow ? ' · narrow' : ''}${tv ? ' · tv' : ''}`;
  const key = `${narrow}|${compact}|${tv}`;
  if (force || key !== lastKey) { lastKey = key; render(); }
}
new ResizeObserver(() => layout()).observe(stage);

/* Начальное состояние из хэша: #v=2&r=phone&p=android */
(function init() {
  const q = new URLSearchParams(location.hash.slice(1));
  if (['1', '2', '3'].includes(q.get('v'))) S.variant = Number(q.get('v'));
  if (RES[q.get('r')]) S.res = q.get('r');
  if (PLATFORMS[q.get('p')]) S.platform = q.get('p');
  if (['conn', 'play', 'search', 'diag', 'about'].includes(q.get('s'))) { S.section = q.get('s'); S.view = 'detail'; }
  buildPanel(); layout(true);
})();
