/* OPT/LAB live dashboard */
const $ = (id) => document.getElementById(id);
const state = {
  asset: null, exchange: null, symbol: null,
  rows: [], expiries: [], activeExpiry: null,
  indexMap: {}, product: 'fcn',
  refreshSecs: 30, refreshTimer: null, countdown: null,
  session: {},
};

const PRODUCTS = ['fcn', 'phoenix', 'dcn', 'accumulator', 'snowball'];
const TAPE_CODES = ['000001', '000300', '000852', '000016', '399001', '399006', '510050', '510300', '510500', '588000'];

/* ---------------- helpers ---------------- */
async function api(path, opts) {
  const r = await fetch(path, opts);
  if (!r.ok) throw new Error(r.status);
  return r.json();
}
const fmt = (v, d = 2) => (v === null || v === undefined || isNaN(v)) ? '—' : Number(v).toFixed(d);
const cls = (v) => v > 0 ? 'up' : v < 0 ? 'down' : '';
const signFmt = (v, d = 2) => (v == null || isNaN(v)) ? '—' : (v > 0 ? '+' : '') + Number(v).toFixed(d);

/* ---------------- session / clock ---------------- */
async function loadSession() {
  try {
    state.session = await api('/api/session');
    const s = state.session;
    const pill = $('tday-pill');
    pill.textContent = 'T ' + (s.trading_day || s.date);
    pill.className = 'pill ' + (s.is_trading_day ? 'open' : 'closed');
    const dot = $('session-dot'), st = $('session-text');
    if (s.is_trading_now) {
      const night = s.night_session && !s.day_session;
      dot.className = 'dot ' + (night ? 'night' : 'live');
      st.textContent = night ? 'NIGHT' : 'LIVE';
      st.className = night ? '' : 'dim';
    } else {
      dot.className = 'dot closed';
      st.textContent = s.is_trading_day ? 'CLOSED' : 'HOLIDAY';
      st.className = 'dim';
    }
    $('prev-tday').textContent = '◀ ' + s.prev_trading_day;
    $('next-tday').textContent = s.next_trading_day + ' ▶';
    state.refreshSecs = s.is_trading_now ? 5 : 30;
  } catch (e) { /* keep last state */ }
}

function startClock() {
  setInterval(() => {
    const d = new Date();
    $('clock').textContent = d.toTimeString().slice(0, 8);
  }, 1000);
}

/* ---------------- sidebar ---------------- */
async function buildSidebar() {
  const data = await api('/api/assets');
  const tree = $('asset-tree');
  tree.innerHTML = '';
  const title = (t) => { const d = document.createElement('div'); d.className = 'asset-title'; d.textContent = t; return d; };

  tree.appendChild(title('COMMODITY'));
  for (const ex of data.commodity) {
    tree.appendChild(exchBlock(ex.exchange.toUpperCase(), ex.symbols.map(s =>
      ({ key: s, label: s.toUpperCase(), name: (ex.names || {})[s] })), 'commodity', ex.exchange));
  }
  tree.appendChild(title('INDEX OPTIONS'));
  for (const ex of data.index) {
    tree.appendChild(exchBlock(ex.exchange.toUpperCase(), ex.symbols.map(s =>
      ({ key: s, label: s, name: (ex.names || {})[s] })), 'index', ex.exchange));
  }
}

function exchBlock(head, items, asset, exchange) {
  const d = document.createElement('div');
  d.className = 'exch-block';
  const h = document.createElement('div');
  h.className = 'exch-head';
  h.innerHTML = `<span>${head}</span>`;
  d.appendChild(h);
  const row = document.createElement('div');
  row.className = 'sym-row';
  for (const it of items) {
    const b = document.createElement('button');
    b.className = 'sym';
    b.textContent = it.label;
    b.title = it.name;
    b.onclick = () => {
      document.querySelectorAll('.sym.active').forEach(x => x.classList.remove('active'));
      b.classList.add('active');
      selectUnderlying(asset, exchange, it.key, it.label, it.name);
    };
    row.appendChild(b);
  }
  d.appendChild(row);
  return d;
}

/* ---------------- chain ---------------- */
function selectUnderlying(asset, exchange, symbol, label, name) {
  state.asset = asset; state.exchange = exchange; state.symbol = symbol;
  $('ch-symbol').textContent = label;
  $('ch-name').textContent = name || '';
  loadChain();
  scheduleRefresh(true);
}

async function loadChain() {
  if (!state.asset) return;
  try {
    const q = new URLSearchParams({ asset: state.asset, exchange: state.exchange });
    q.set('symbol', state.symbol);
    const data = await api('/api/chain?' + q);
    state.rows = data.rows || [];
    buildExpiries();
    renderChain();
    $('data-age').textContent = 'updated ' + new Date().toTimeString().slice(0, 8);
  } catch (e) {
    state.rows = [];
    renderChain();
    $('data-age').textContent = 'feed unavailable';
  }
}

function expiryKey(r) {
  if (r._expiry) return String(r._expiry);
  return r['剩余日'] != null ? String(r['剩余日']) : 'ALL';
}

function buildExpiries() {
  const keys = [...new Set(state.rows.map(expiryKey))].sort((a, b) => Number(a) - Number(b));
  state.expiries = keys;
  if (!keys.includes(state.activeExpiry)) state.activeExpiry = keys[0] || null;
  const tabs = $('expiry-tabs');
  tabs.innerHTML = '';
  for (const k of keys) {
    const t = document.createElement('span');
    t.className = 'expiry-tab' + (k === state.activeExpiry ? ' active' : '');
    const days = Number(k);
    t.textContent = /^\d{4}$/.test(k) ? k : (isNaN(days) ? k : `${k}D`);
    t.onclick = () => { state.activeExpiry = k; buildExpiries(); renderChain(); };
    tabs.appendChild(t);
  }
}

function isCall(r) {
  const code = String(r['代码'] || '');
  if (code.includes('-C-')) return true;
  if (code.includes('-P-')) return false;
  const name = String(r['名称'] || '');
  if (name.includes('购')) return true;
  if (name.includes('沽')) return false;
  return /C\d+$/.test(code) || code.includes('C');
}

function renderChain() {
  const body = $('chain-body');
  body.innerHTML = '';
  const rows = state.rows.filter(r => expiryKey(r) === state.activeExpiry);
  $('chain-empty').style.display = rows.length ? 'none' : 'flex';

  const grid = new Map();
  for (const r of rows) {
    const k = Number(r['行权价']);
    if (isNaN(k)) continue;
    if (!grid.has(k)) grid.set(k, { strike: k, call: null, put: null });
    grid.get(k)[isCall(r) ? 'call' : 'put'] = r;
  }
  const sorted = [...grid.values()].sort((a, b) => a.strike - b.strike);
  for (const g of sorted) {
    const tr = document.createElement('tr');
    tr.appendChild(td(fmt(g.call?.['最新价'], 2), cls(g.call?.['涨跌额']), 'num'));
    tr.appendChild(td(signFmt(g.call?.['涨跌幅']) + (g.call ? '%' : ''), cls(g.call?.['涨跌幅']), 'num'));
    tr.appendChild(td(fmt(g.call?.['成交量'], 0), '', 'num'));
    tr.appendChild(td(fmt(g.call?.['持仓量'], 0), '', 'num'));
    const st = document.createElement('td');
    st.className = 'strike num'; st.textContent = fmt(g.strike, 0);
    tr.appendChild(st);
    tr.appendChild(td(fmt(g.put?.['最新价'], 2), cls(g.put?.['涨跌额']), 'num'));
    tr.appendChild(td(signFmt(g.put?.['涨跌幅']) + (g.put ? '%' : ''), cls(g.put?.['涨跌幅']), 'num'));
    tr.appendChild(td(fmt(g.put?.['成交量'], 0), '', 'num'));
    tr.appendChild(td(fmt(g.put?.['持仓量'], 0), '', 'num'));
    body.appendChild(tr);
  }
  updateSpotDisplay();
}

function td(text, klass, align) {
  const d = document.createElement('td');
  d.textContent = text;
  if (klass) d.className = klass;
  if (align) d.classList.add(align);
  return d;
}

function updateSpotDisplay() {
  const spot = state.asset === 'index' ? state.indexMap[state.symbol] : null;
  $('ch-spot').textContent = spot ? fmt(spot, spot > 500 ? 2 : 3) : '';
  $('ch-updated').textContent = state.rows.length ? `${state.rows.length} contracts` : 'no data';
  if (spot) $('p-spot').value = spot;
}

/* ---------------- index tape ---------------- */
async function loadIndex() {
  try {
    const data = await api('/api/index');
    const inner = $('tape-inner');
    inner.innerHTML = '';
    for (const r of data.rows) {
      const code = String(r['代码']);
      if (!TAPE_CODES.includes(code)) continue;
      state.indexMap[code] = Number(r['最新价']);
      const item = document.createElement('span');
      item.className = 'tape-item';
      const chg = parseFloat(r['涨跌幅']);
      item.innerHTML = `<span class="tn">${r['名称'] || code}</span><b class="${cls(chg)}">${fmt(r['最新价'], 2)}</b><b class="${cls(chg)}">${signFmt(chg)}%</b>`;
      inner.appendChild(item);
    }
  } catch (e) { /* tape stays stale */ }
}

/* ---------------- refresh loop ---------------- */
function scheduleRefresh(immediate) {
  clearTimeout(state.refreshTimer);
  clearInterval(state.countdown);
  let left = state.refreshSecs;
  drawRing(1);
  $('refresh-count').textContent = left;
  state.countdown = setInterval(() => {
    left -= 1;
    if (left <= 0) left = state.refreshSecs;
    $('refresh-count').textContent = left;
    drawRing(left / state.refreshSecs);
  }, 1000);
  const tick = async () => {
    await loadChain();
    state.refreshTimer = setTimeout(tick, state.refreshSecs * 1000);
  };
  if (immediate) tick();
  else state.refreshTimer = setTimeout(tick, state.refreshSecs * 1000);
}
function drawRing(f) {
  const c = 2 * Math.PI * 9;
  $('ring-fg').style.strokeDasharray = c;
  $('ring-fg').style.strokeDashoffset = c * (1 - f);
}

/* ---------------- pricing lab ---------------- */
function buildLab() {
  const tabs = $('product-tabs');
  for (const p of PRODUCTS) {
    const t = document.createElement('span');
    t.className = 'ptab' + (p === state.product ? ' active' : '');
    t.textContent = p.toUpperCase();
    t.onclick = () => {
      state.product = p;
      document.querySelectorAll('.ptab').forEach(x => x.classList.remove('active'));
      t.classList.add('active');
      reprice();
    };
    tabs.appendChild(t);
  }
  $('p-spot').value = 100; $('p-vol').value = 0.20; $('p-rate').value = 0.02;
  $('p-coupon').value = 0.15; $('p-ko').value = 1.00; $('p-ki').value = 0.80;
  $('p-tenor').value = 12; $('p-paths').value = 25000;
  updateTenorLabel();
  $('p-tenor').oninput = updateTenorLabel;
  $('reprice').onclick = reprice;
  let deb;
  document.querySelectorAll('#lab input, #lab select').forEach(el => {
    el.addEventListener('change', () => { clearTimeout(deb); deb = setTimeout(reprice, 500); });
  });
}

function updateTenorLabel() { $('tenor-val').textContent = $('p-tenor').value + 'M'; }

async function reprice() {
  const btn = $('reprice');
  btn.disabled = true;
  $('pv-value').textContent = '…';
  $('pv-value').className = '';
  try {
    const params = {
      spot: parseFloat($('p-spot').value) || 100,
      vol: parseFloat($('p-vol').value) || 0.2,
      rate: parseFloat($('p-rate').value) || 0,
      coupon: parseFloat($('p-coupon').value) || 0,
      ko_barrier: parseFloat($('p-ko').value) || 1,
      ki_barrier: parseFloat($('p-ki').value) || 0.8,
      tenor_months: parseInt($('p-tenor').value) || 12,
      paths: Math.min(parseInt($('p-paths').value) || 25000, 200000),
      buyer: $('p-side').value === 'buyer',
    };
    const data = await api('/api/price', {
      method: 'POST', headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ product: state.product, params }),
    });
    if (!data.ok) throw new Error(data.error || 'pricing failed');
    const r = data.result;
    const pv = r.PV;
    const pvEl = $('pv-value');
    pvEl.textContent = fmt(pv, 4);
    pvEl.className = pv >= 0 ? 'pos' : 'neg';
    const pct = params.spot ? pv / params.spot * 100 : null;
    $('pv-sub').textContent = `${fmt(pct, 3)}% of notional · ${r._start} → ${r._end}`;
    $('g-delta').textContent = fmt(r.Delta, 4);
    $('g-gamma').textContent = fmt(r.Gamma, 4);
    $('g-vega').textContent = fmt(r.Vega, 3);
    $('g-theta').textContent = fmt(r.Theta, 3);
    $('g-rho').textContent = fmt(r.Rho, 3);
    $('g-obs').textContent = r._observations;
    $('lab-status').textContent = `${r._engine} · ${params.paths.toLocaleString()} paths`;
  } catch (e) {
    $('pv-value').textContent = '—'; $('pv-value').className = '';
    $('pv-sub').textContent = '';
    $('lab-status').textContent = String(e.message || e).slice(0, 90);
  } finally { btn.disabled = false; }
}

/* ---------------- boot ---------------- */
(async function boot() {
  startClock();
  buildLab();
  try { await buildSidebar(); } catch (e) {}
  await loadSession();
  await loadIndex();
  reprice();
  scheduleRefresh(true);
  setInterval(loadSession, 60000);
  setInterval(loadIndex, 15000);
})();
