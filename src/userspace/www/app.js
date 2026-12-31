/* SPDX-License-Identifier: GPL-2.0-or-later */
'use strict';
// Router admin UI (OpenWrt LuCI-style layout). No libraries, no external requests, no inline styles or innerHTML.
const $ = id => document.getElementById(id);
const h = (tag, a, ...kids) => {
  const e = document.createElement(tag);
  for (const k in a || {}) {
    if (k.startsWith('on')) e[k] = a[k];
    else if (a[k] === true) e.setAttribute(k, '');
    else if (a[k] !== false && a[k] != null) e.setAttribute(k, a[k]);
  }
  e.append(...kids.flat(9).filter(x => x != null && x !== false));
  return e;
};
const put = (...kids) => $('main').replaceChildren(...kids.flat(9).filter(Boolean));
const NSVG = 'http://www.w3.org/2000/svg';
const svg = (tag, a, ...kids) => { const e = document.createElementNS(NSVG, tag); for (const k in a || {}) e.setAttribute(k, a[k]); e.append(...kids.filter(Boolean)); return e; };
let noteT;
const note = t => { $('note').textContent = t; clearTimeout(noteT); noteT = setTimeout(() => $('note').textContent = '', 6000); };
const sleep = ms => new Promise(r => setTimeout(r, ms));

async function api(cmd, data, raw, ms = 8000) {
  const ac = new AbortController();
  const to = setTimeout(() => ac.abort(), ms);
  let r;
  try {
    r = await fetch('/api/' + cmd, { method: 'POST', headers: { 'X-A8': '1' }, body: raw || JSON.stringify(data || {}), signal: ac.signal });
  } catch (e) {
    throw Error(e && e.name == 'AbortError' ? 'Request timed out. Retrying…' : 'Router unreachable. Check your connection.');
  } finally {
    clearTimeout(to);
  }
  const j = await r.json().catch(() => ({ error: 'Invalid response from router.' }));
  if (r.status == 401 && cmd != 'login' && cfg) { cfg = null; setPolling(null); login(); }
  if (!r.ok) { const e = j.error || 'Request failed'; throw Error(e[0].toUpperCase() + e.slice(1) + '.'); }
  return j;
}
let cfg = null, st = {}, hello = {};
const feat = () => hello.feat || { sqm: true, wg: true, pppoe: true, ssh: true, ipv6: true, roam: true };
const load = async () => { cfg = await api('config'); };
const save = async (ch, msg) => { await api('set', ch); await load(); note(msg || 'Settings saved and applied.'); };

// --- forms & UI helpers -----------------------------------------------------------------------
let uid = 0;
function field(key, label, type, o = {}) {
  const id = 'f' + ++uid, v = o.value ?? cfg?.[key] ?? '';
  const help = o.help && h('p', { class: 'help', id: id + 'h' }, o.help);
  const a = { id, name: key, 'aria-describedby': o.help && id + 'h', required: o.req, autocomplete: o.auto || 'off' };
  let i;
  if (type == 'check') { i = h('input', { ...a, type: 'checkbox' }); i.checked = v == '1'; return h('div', {}, h('div', { class: 'check' }, i, h('label', { for: id }, label)), help); }
  if (Array.isArray(type)) { i = h('select', a, type.map(([val, t]) => h('option', { value: val }, t))); i.value = v; }
  else if (type == 'area') { i = h('textarea', { ...a, spellcheck: 'false' }); i.value = v; }
  else { i = h('input', { ...a, type: type == 'pass' ? 'password' : 'text', inputmode: type == 'num' ? 'numeric' : null, placeholder: o.hint, maxlength: o.max, autocapitalize: 'none', spellcheck: 'false' }); i.value = v; }
  const show = type == 'pass' && h('div', { class: 'check' }, h('input', { type: 'checkbox', id: id + 's', onchange: e => i.type = e.target.checked ? 'text' : 'password' }), h('label', { for: id + 's' }, 'Show password'));
  return h('div', {}, h('label', { for: id }, label), i, help, show);
}
const values = f => Object.fromEntries([...f.elements].filter(e => e.name).map(e => [e.name, e.type == 'checkbox' ? (e.checked ? '1' : '0') : e.value.trim()]));
function form(title, fields, go, btn = 'Save & Apply', more) {
  const bad = h('div', { role: 'alert' }), b = h('button', {}, btn);
  return h('form', { class: 'card', novalidate: true, onsubmit: async e => {
    e.preventDefault(); b.disabled = true; bad.replaceChildren();
    try { await go(values(e.target), e.target); } catch (x) { bad.replaceChildren(h('p', { class: 'msg bad' }, x.message)); }
    b.disabled = false;
  } }, title && h('h2', {}, title), fields, bad, h('div', { class: 'row' }, b, more));
}
const changed = v => Object.fromEntries(Object.entries(v).filter(([k, x]) => x != (cfg[k] ?? '')));
const settings = (title, fields, msg) => form(title, fields, v => save(changed(v), msg));
const list = k => Object.keys(cfg).filter(x => x.startsWith(k + '.') && /^\d+$/.test(x.slice(k.length + 1))).map(x => [x, cfg[x]]).sort((a, b) => a[0].slice(k.length + 1) - b[0].slice(k.length + 1));
const free = k => { for (let i = 0; ; i++) if (!((k + '.' + i) in (cfg || {}))) return k + '.' + i; };
const ask = q => confirm(q);
const dl = o => h('dl', {}, Object.entries(o).filter(x => x[1] !== '' && x[1] != null).map(([k, v]) => [h('dt', {}, k), h('dd', {}, v)]));
const card = (t, ...k) => h('section', { class: 'card' }, t && h('h2', {}, t), k);
const size = n => { for (const u of ['B', 'KB', 'MB', 'GB', 'TB']) { if (n < 1000 || u == 'TB') return (n < 10 && u != 'B' ? n.toFixed(1) : Math.round(n)) + ' ' + u; n /= 1000; } };
const ago = s => s < 90 ? s + 's' : s < 5400 ? Math.round(s / 60) + 'm' : s < 172800 ? Math.round(s / 3600) + 'h' : Math.round(s / 86400) + 'd';
const sigPct = s => { const n = parseInt(s, 10); return Number.isNaN(n) ? 0 : Math.max(5, Math.min(100, Math.round((n + 95) * 1.8))); };
const badge = (cls, txt) => h('span', { class: 'badge ' + cls }, txt);
const bar = (label, used, total, unit, noteTxt) => {
  const pct = total > 0 ? Math.max(0, Math.min(100, Math.round(used * 100 / total))) : 0;
  const cls = pct >= 90 ? 'crit' : pct >= 75 ? 'warn' : '';
  return h('div', { class: 'meter' },
    h('div', { class: 'meter-h' }, h('span', {}, label), h('span', { class: 'mono' }, noteTxt || (used + ' / ' + total + (unit ? ' ' + unit : '') + ' (' + pct + '%)'))),
    h('progress', { class: 'pbar ' + cls, value: '' + pct, max: '100', 'aria-label': label }));
};
const spark = pts => {
  const W = 280, H = 64, max = Math.max(1024, ...pts.flat());
  const line = (i, cls) => pts.length < 2 ? null : svg('polyline', {
    class: 'sp ' + cls,
    points: pts.map((p, x) => `${(x * W / (Math.max(1, pts.length - 1))).toFixed(1)},${(H - 4 - (p[i] / max) * (H - 8)).toFixed(1)}`).join(' ')
  });
  return h('div', { class: 'spark-wrap' },
    svg('svg', { viewBox: `0 0 ${W} ${H}`, class: 'spark', preserveAspectRatio: 'none', role: 'img', 'aria-label': 'Live download and upload rate' },
      svg('line', { x1: 0, y1: H / 2, x2: W, y2: H / 2, class: 'sp-grid' }),
      svg('line', { x1: 0, y1: H - 4, x2: W, y2: H - 4, class: 'sp-grid' }),
      line(0, 'rx'), line(1, 'tx')),
    h('div', { class: 'spark-leg' }, h('span', { class: 'rx' }, 'RX ↓'), h('span', { class: 'tx' }, 'TX ↑'), h('span', { class: 'soft' }, 'peak ' + size(max) + '/s')));
};
const cpuSpark = pts => {
  const W = 280, H = 56;
  const max = Math.max(10, ...pts), avg = pts.length ? Math.round(pts.reduce((a, b) => a + b, 0) / pts.length) : 0;
  const pk = pts.length ? Math.max(...pts) : 0;
  const line = pts.length < 2 ? null : svg('polyline', {
    class: 'sp tx',
    points: pts.map((p, x) => `${(x * W / (Math.max(1, pts.length - 1))).toFixed(1)},${(H - 4 - (p / max) * (H - 8)).toFixed(1)}`).join(' ')
  });
  return h('div', { class: 'spark-wrap' },
    svg('svg', { viewBox: `0 0 ${W} ${H}`, class: 'spark', preserveAspectRatio: 'none', role: 'img', 'aria-label': 'CPU usage last 10 minutes' },
      svg('line', { x1: 0, y1: H / 2, x2: W, y2: H / 2, class: 'sp-grid' }),
      svg('line', { x1: 0, y1: H - 4, x2: W, y2: H - 4, class: 'sp-grid' }),
      line),
    h('div', { class: 'spark-leg' }, h('span', { class: 'tx' }, 'CPU (10m)'), h('span', { class: 'soft' }, 'avg ' + avg + '% · peak ' + pk + '%')));
};
const parts = () => ({
  pppoe: h('div', {}, field('wan.user', 'PPPoE username', 'text', { max: 128 }), field('wan.pass', 'PPPoE password', 'pass', { max: 128 })),
  static: h('div', {}, field('wan.ip', 'IPv4 address (CIDR)', 'text', { hint: '203.0.113.10/24' }), field('wan.gw', 'Default gateway', 'text'), field('wan.dns1', 'Primary DNS', 'text'), field('wan.dns2', 'Secondary DNS', 'text')),
  wifi: h('div', {}, field('uplink.ssid', 'Upstream Wi-Fi SSID', 'text', { max: 32, help: 'Exact network name (case-sensitive).' }), field('uplink.key', 'Upstream Wi-Fi password', 'pass', { max: 63 }), field('uplink.band', 'Uplink radio band', [['5', '5 GHz (higher speed, supports DFS channels)'], ['2', '2.4 GHz (longer range)']], { value: cfg?.['uplink.band'] || '5', help: 'This band connects as STA client; the other band serves your AP.' })),
});
const pick = (box, g) => { const s = box.querySelector('select'), f = () => { for (const k in g) g[k].hidden = s.value != k; }; s.addEventListener('change', f); f(); return [box, Object.values(g)]; };
const wg = (text, k) => (text.match(new RegExp('^\\s*' + (k == 'SSHKey' ? '#?\\s*' : '') + k + '\\s*=\\s*(.+?)\\s*$', 'im')) || [])[1] || '';
const TUN = 'WireGuard config generated by your management hub (starts with [Interface]).';
function tunnel(text, host) {
  const c = {};
  if (text) {
    for (const k of ['PrivateKey', 'Address', 'PublicKey', 'AllowedIPs']) if (!wg(text, k)) throw Error('Incomplete WireGuard config: missing ' + k);
    const ip = k => wg(text, k).split(',')[0].trim().replace(/\/32$/, ''), key = wg(text, 'SSHKey').split(/\s+/).slice(0, 2).join(' ');
    Object.assign(c, { 'mgmt.key': wg(text, 'PrivateKey'), 'mgmt.ip': ip('Address'), 'mgmt.hub': ip('AllowedIPs'), 'mgmt.peer': wg(text, 'PublicKey'), 'mgmt.psk': wg(text, 'PresharedKey'), 'mgmt.host': wg(text, 'Endpoint'), 'ssh.on': '1' });
    if (key && !(cfg && list('ssh.key').some(x => x[1].startsWith(key)))) c[free('ssh.key')] = key;
  }
  if (host && host != (cfg?.['mgmt.host'] || '')) c['mgmt.host'] = host;
  return c;
}
function inner(f, go, more) { const x = form(null, f, go, 'Save', more); x.className = ''; return x; }
function file(name, text) { const u = URL.createObjectURL(new Blob([text])); h('a', { href: u, download: name }).click(); setTimeout(() => URL.revokeObjectURL(u), 5000); }
async function moveLan() { await api('set', { 'lan.ip': '192.168.10.1/24' }); moved('192.168.10.1/24'); }
function moved(a) { const u = 'http://' + a.split('/')[0] + '/'; setPolling(null); put(card('Management address changed', h('p', {}, 'Reconnect to the network (or toggle Wi-Fi), then open:'), h('p', { class: 'big' }, h('a', { href: u }, u)))); }
async function wait(t, more, ms = 8000) {
  setPolling(null); cfg = null; $('top').hidden = true;
  put(card(null, h('p', { class: 'big' }, t), more && h('p', {}, more), h('p', { role: 'status' }, 'This page reloads automatically when ready.'), h('progress', { 'aria-label': 'Waiting for router' })));
  await sleep(ms);
  for (; ;) { try { await api('hello'); return start(); } catch { await sleep(3000); } }
}
const wifiState = () => st.wifi && h('div', { class: 'msg' }, st.wifi == 'starting' ? 'Wi-Fi subsystem is starting…' : 'Wi-Fi unavailable: ' + st.wifi + '. Ethernet ports remain active.', st.wifi.startsWith('kept off') && h('div', { class: 'row' }, h('button', { onclick: async () => { await api('radio'); note('Restarting Wi-Fi radio…'); show(); } }, 'Retry radio')));

// --- Blocklist presets (daily auto-update built into a8 dns.rs) -------------------------------
const ADBLOCK_PRESETS = [
  ['AdGuard DNS Filter', 'https://adguardteam.github.io/AdGuardSDNSFilter/Filters/filter.txt'],
  ['HaGeZi Light', 'https://cdn.jsdelivr.net/gh/hagezi/dns-blocklists@latest/wildcard/light-onlydomains.txt'],
  ['HaGeZi Multi Normal', 'https://cdn.jsdelivr.net/gh/hagezi/dns-blocklists@latest/wildcard/multi-onlydomains.txt'],
  ['OISD Small', 'https://small.oisd.nl/domainswild'],
  ['StevenBlack Hosts', 'https://raw.githubusercontent.com/StevenBlack/hosts/master/hosts'],
];

// --- pages ------------------------------------------------------------------------------------
let last, timer, hist = [], devs = [], pollFn = null, navGen = 0, pollBusy = false;
let liveOn = (() => { try { return localStorage.getItem('a8_live') !== '0'; } catch { return true; } })();
const stopPolling = () => { if (timer) { clearTimeout(timer); timer = null; } };
const schedulePoll = (gen) => {
  stopPolling();
  if (!liveOn || !pollFn || document.hidden || gen !== navGen) return;
  timer = setTimeout(async () => {
    timer = null;
    if (!liveOn || !pollFn || document.hidden || gen !== navGen) return;
    if (!pollBusy) {
      pollBusy = true;
      try { await pollFn(); } catch { const ts = $('dash-ts'); if (ts) ts.textContent = 'Connection slow — retrying…'; }
      finally { pollBusy = false; }
    }
    schedulePoll(gen);
  }, 5000);
};
const setPolling = fn => {
  stopPolling(); pollFn = fn || null;
  schedulePoll(navGen);
};
const updateLiveBtn = () => {
  const b = $('live'); if (!b) return;
  b.textContent = liveOn ? '● Live: ON' : '○ Live: OFF';
  b.classList.toggle('on', liveOn);
};
const pageOk = k => {
  const f = feat();
  if (k == 'vpn') return f.wg;
  if (k == 'usteer' || k == 'roam') return f.roam;
  if (k == 'ssh') return f.ssh || f.wg;
  return !!pages[k];
};

const pages = {
  // === STATUS ===
  home: ['Overview', async () => {
    const myGen = navGen;
    const box = h('div', { class: 'dash' });
    put(h('div', { class: 'page-h' }, h('h1', {}, 'Status Overview'), h('span', { class: 'help', id: 'dash-ts' }, '')), box);
    let tick = 0;
    const draw = async () => {
      st = await api('status');
      if (myGen !== navGen) return;
      if (tick++ % 2 == 0) { const d = await api('devices').catch(() => devs); if (myGen !== navGen) return; devs = d; }
      const w = st.wan, t = Date.now();
      let rate = null;
      if (last && t > last.t && t - last.t < 30000) {
        rate = [Math.max(0, w.rx - last.rx) * 1000 / (t - last.t), Math.max(0, w.tx - last.tx) * 1000 / (t - last.t)];
        hist.push(rate);
        if (hist.length > 60) hist.shift();
      } else if (st.rate_hist && st.rate_hist.length > 0 && hist.length == 0) {
        hist = st.rate_hist.slice(-60);
        rate = hist[hist.length - 1];
      }
      last = { t, rx: w.rx, tx: w.tx };
      const on = w.cable && (w.ip || w.ip6), u = w.wifi;
      const memTotal = Math.round(st.mem / 1024), memFree = Math.round(st.free / 1024), memUsed = Math.max(0, memTotal - memFree);
      const wanState = st.mode == 'ap' ? ['ok', 'Bridge (AP)'] : on && st.online ? ['ok', 'Online'] : on ? ['warn', 'No Internet'] : u ? (u.on ? ['warn', 'Waiting for IP'] : ['bad', 'Disconnected']) : w.cable ? ['warn', 'Connecting'] : ['bad', 'No Cable'];
      const modeLbl = st.mode == 'ap' ? 'Dumb AP' : u ? 'Repeater' : 'Router';
      const country = cfg['wifi.country'] || 'US';
      const dnsBlockedPct = st.dns && st.dns.total > 0 ? (st.dns.blocked * 100 / st.dns.total).toFixed(1) : '0.0';
      const usteerPeers = st.usteer || [];
      const portSpd = (up, spd, full) => !up ? 'Down' : spd >= 1000 ? (spd / 1000) + ' Gbps' + (full ? ' FD' : '') : spd > 0 ? spd + ' Mbps' + (full ? ' FD' : '') : 'Up';
      const portStrip = h('div', { class: 'ports' },
        h('div', { class: 'port ' + (w.cable ? 'up' : 'dn') }, h('b', {}, st.mode == 'ap' ? 'LAN/WAN' : u ? 'UPLINK' : 'WAN'), h('span', {}, w.cable ? (u ? (u.signal ? u.signal + ' dBm' : 'Linked') : portSpd(true, w.speed, w.full)) : 'Down')),
        ...(st.ports || []).map(p => h('div', { class: 'port ' + (p.up ? 'up' : 'dn') }, h('b', {}, p.name.toUpperCase()), h('span', {}, portSpd(p.up, p.speed, p.full)))));
      const devFind = (k, m) => list(k).find(x => x[1].split('|')[0].toLowerCase() == m);
      const sorted = [...devs].sort((a, b) => b.on - a.on || (a.name || a.ip).localeCompare(b.name || b.ip));
      const onlineCount = sorted.filter(x => x.on).length;
      const devTable = sorted.length ? h('div', { class: 'tbl-wrap' }, h('table', { class: 'tbl' },
        h('thead', {}, h('tr', {}, h('th', {}, 'Hostname'), h('th', {}, 'IPv4'), h('th', {}, 'MAC'), h('th', {}, 'Signal / Flags'), h('th', {}, 'Status'))),
        h('tbody', {}, sorted.map(x => {
          const n = devFind('dev', x.mac), nm = n ? n[1].split('|')[1] : x.name || 'Unnamed';
          const blocked = n && n[1].split('|')[2] == '1';
          const flags = [x.guest && 'guest', x.signal && x.signal + ' dBm', blocked && 'blocked'].filter(Boolean).join(', ') || '–';
          return h('tr', {},
            h('td', {}, h('b', {}, nm)),
            h('td', { class: 'mono' }, x.ip || x.ip6 || '–'),
            h('td', { class: 'mono soft' }, x.mac),
            h('td', { class: 'soft' }, flags),
            h('td', {}, badge(x.on ? 'ok' : 'idle', x.on ? 'Online' : 'Idle')));
        })))) : h('p', { class: 'help' }, 'No devices seen yet.');
      const vpnItems = [];
      if (st.wg) vpnItems.push(['WireGuard Server', st.wg.filter(p => p.ago && p.ago < 200).length + ' / ' + st.wg.length + ' peers active']);
      if (st.vpn && st.vpn[0]) { const v = st.vpn[0]; vpnItems.push(['VPN Client', v.ago && v.ago < 200 ? 'Connected (' + v.from + ')' : 'No handshake yet']); }
      if (st.mgmt && st.mgmt[0]) { const m = st.mgmt[0]; vpnItems.push(['Remote Mgmt', m.ago && m.ago < 200 ? 'Connected' : 'No handshake yet']); }
      const ts = $('dash-ts'); if (ts) ts.textContent = 'Updated ' + new Date().toLocaleTimeString();
      box.replaceChildren(...[
        !st.firewall && h('p', { class: 'msg bad', role: 'alert' }, 'Firewall failed to load; forwarding is disabled. Check Status → System Log.'),
        !st.saved && h('p', { class: 'msg bad', role: 'alert' }, 'Settings cannot be saved to flash right now. Changes will be lost on reboot.'),
        w.clash && h('div', { class: 'msg' }, h('p', {}, 'WAN subnet conflicts with LAN subnet. Change the LAN range to restore connectivity.'), h('button', { onclick: moveLan }, 'Move LAN to 192.168.10.1/24')),
        wifiState(),
        h('div', { class: 'grid2' },
          card('System', h('table', { class: 'kv' },
            h('tr', {}, h('th', {}, 'Hostname'), h('td', {}, cfg['sys.name'] || 'router')),
            h('tr', {}, h('th', {}, 'Firmware'), h('td', { class: 'mono' }, st.version)),
            h('tr', {}, h('th', {}, 'Local Time'), h('td', {}, st.synced ? new Date(st.time * 1000).toLocaleString() : 'Waiting for NTP')),
            h('tr', {}, h('th', {}, 'Uptime'), h('td', {}, ago(st.uptime))),
            h('tr', {}, h('th', {}, 'Load Average'), h('td', { class: 'mono' }, st.load || '–')),
            h('tr', {}, h('th', {}, 'Status'), h('td', { class: 'badges' }, badge('idle', modeLbl), badge(st.firewall ? 'ok' : 'bad', st.firewall ? 'Firewall OK' : 'Firewall Off'), badge(st.saved ? 'ok' : 'bad', st.saved ? 'Flash RW' : 'Flash RO'))))),
          card('Memory & Services',
            bar('CPU Usage', st.cpu || 0, 100, '%', (st.cpu ?? 0) + '%'),
            st.cpu_hist && st.cpu_hist.length > 0 && cpuSpark(st.cpu_hist),
            bar('Memory Used', memUsed, memTotal, 'MB', memUsed + ' / ' + memTotal + ' MB (' + (memTotal ? Math.round(memUsed * 100 / memTotal) : 0) + '%)'),
            st.zram && bar('ZRam Swap', Math.round(st.zram.used_kb / 1024), Math.max(1, Math.round(st.zram.disk_kb / 1024)), 'MB', st.zram.used_kb + ' kB / ' + Math.round(st.zram.disk_kb / 1024) + ' MB'),
            bar('Active Connections', st.conns || 0, Math.max(256, st.conns || 0), '', '' + (st.conns || 0) + ' tracked'),
            st.dns && h('div', { class: 'subkv' },
              h('div', { class: 'kv-row' }, h('span', {}, 'DNS Encryption'), badge(st.dns.tls ? 'ok' : cfg['dns.mode'] == 'isp' ? 'warn' : 'idle', st.dns.tls ? 'DoT Active' : cfg['dns.mode'] == 'isp' ? 'Plain ISP' : 'On demand')),
              h('div', { class: 'kv-row' }, h('span', {}, 'Queries / Blocked'), h('span', { class: 'mono' }, st.dns.total + ' / ' + (cfg['dns.block'] == '1' ? st.dns.blocked + ' (' + dnsBlockedPct + '%)' : 'off'))),
              cfg['dns.block'] == '1' && h('div', { class: 'kv-row' }, h('span', {}, 'Adblock Domains'), h('span', { class: 'mono' }, st.dns.names.toLocaleString() + (st.dns_ok ? ' (daily)' : ' (pending)')))),
            h('div', { class: 'subkv' },
              h('div', { class: 'badges' },
                h('a', { href: '#time' }, badge(cfg['ntp.on'] == '1' ? (st.synced ? 'ok' : 'warn') : 'idle', 'NTP: ' + (cfg['ntp.on'] == '1' ? (st.synced ? 'OK' : 'wait') : 'off'))),
                h('a', { href: '#dns' }, badge(cfg['dns.block'] == '1' ? (st.dns_ok ? 'ok' : 'warn') : 'idle', 'Adblock: ' + (cfg['dns.block'] == '1' ? (st.dns_ok ? 'ON' : 'sync') : 'off'))),
                h('a', { href: '#ddns' }, badge(cfg['ddns.on'] == '1' ? (st.ddns && st.ddns.ok ? 'ok' : 'warn') : 'idle', 'DDNS: ' + (cfg['ddns.on'] == '1' ? (st.ddns && st.ddns.ok ? 'OK' : 'wait') : 'off'))),
                feat().ssh && h('a', { href: '#ssh' }, badge(cfg['ssh.on'] == '1' ? 'ok' : 'idle', 'SSH: ' + (cfg['ssh.on'] == '1' ? 'ON' : 'off'))),
                feat().roam && h('a', { href: '#roam' }, badge(cfg['wifi.roam'] == '1' ? 'ok' : 'idle', '11r/k/v: ' + (cfg['wifi.roam'] == '1' ? 'ON' : 'off'))),
                feat().roam && h('a', { href: '#usteer' }, badge(cfg['wifi.usteer'] == '1' ? 'ok' : 'idle', 'usteer: ' + (cfg['wifi.usteer'] == '1' ? (usteerPeers.length + ' peers') : 'off'))),
                feat().sqm && st.mode != 'ap' && h('a', { href: '#net' }, badge(cfg['sqm.on'] == '1' ? 'ok' : 'idle', 'SQM: ' + (cfg['sqm.on'] == '1' ? 'ON' : 'off'))),
                h('a', { href: '#cron' }, badge(st.cron_n > 0 ? 'ok' : 'idle', 'Cron: ' + (st.cron_n || 0))),
                h('a', { href: '#leds' }, badge(cfg['led.on'] == '1' ? 'ok' : 'idle', 'LEDs: ' + (cfg['led.on'] == '1' ? 'ON' : 'off'))))),
            vpnItems.length > 0 && h('div', { class: 'subkv' }, vpnItems.map(([k, v]) => h('div', { class: 'kv-row' }, h('span', {}, k), h('span', { class: 'mono' }, v)))))),
        card(h('span', { class: 'card-h' }, 'Network & Interfaces', badge(wanState[0], wanState[1])),
          h('div', { class: 'grid2 inner-g' },
            h('table', { class: 'kv' },
              h('tr', {}, h('th', {}, 'Mode / Source'), h('td', {}, st.mode == 'ap' ? 'Dumb AP (' + (cfg['ap.proto'] || 'dhcp') + ')' : u ? 'Wi-Fi STA: ' + u.ssid : 'Ethernet (' + (w.proto || 'dhcp') + ')')),
              h('tr', {}, h('th', {}, 'IPv4 Address'), h('td', { class: 'mono' }, w.ip || '–')),
              h('tr', {}, h('th', {}, 'Gateway'), h('td', { class: 'mono' }, w.gw || '–')),
              h('tr', {}, h('th', {}, 'DNS'), h('td', { class: 'mono' }, (w.dns && w.dns.length) ? w.dns.join(', ') : '–')),
              feat().ipv6 && w.ip6 && h('tr', {}, h('th', {}, 'IPv6'), h('td', { class: 'mono' }, w.ip6 + (w.net6 ? ' (' + w.net6 + ')' : ''))),
              h('tr', {}, h('th', {}, 'Connected'), h('td', {}, on && w.up ? ago(w.up) : '–'))),
            h('div', {},
              h('div', { class: 'rates' },
                h('div', {}, h('span', { class: 'soft' }, st.mode == 'ap' ? 'Bridge RX' : 'Download'), h('b', { class: 'mono rx' }, rate ? size(rate[0]) + '/s' : '–'), h('span', { class: 'help' }, 'Total ' + size(w.rx))),
                h('div', {}, h('span', { class: 'soft' }, st.mode == 'ap' ? 'Bridge TX' : 'Upload'), h('b', { class: 'mono tx' }, rate ? size(rate[1]) + '/s' : '–'), h('span', { class: 'help' }, 'Total ' + size(w.tx)))),
              spark(hist))),
          portStrip),
        card(h('span', { class: 'card-h' }, 'Wireless', h('span', { class: 'badges' }, badge('idle', 'Country: ' + country), cfg['wifi.roam'] == '1' && feat().roam && badge('ok', '802.11r/k/v: ' + (cfg['wifi.md'] || 'abcd')))),
          h('div', { class: 'wlist' },
            u && h('div', { class: 'wrow' },
              h('div', { class: 'whead' }, h('b', {}, (u.band == '5' ? '5 GHz' : '2.4 GHz') + ' Uplink (STA)'), badge(u.on ? 'ok' : 'bad', u.on ? 'Connected' : 'Down')),
              h('div', { class: 'wmeta' },
                h('span', {}, 'SSID: ', h('b', {}, u.ssid)),
                u.on && h('span', {}, 'Channel: ', h('b', { class: 'mono' }, u.chan)),
                u.link && h('span', {}, 'Rate: ', h('b', { class: 'mono' }, u.link)),
                !u.on && u.why && h('span', { class: 'err' }, u.why)),
              u.on && u.signal && bar('Signal Strength', sigPct(u.signal), 100, '', u.signal + ' dBm')),
            st.radios.map(x => {
              const isUp = u && u.band == (x.five ? '5' : '2');
              const band = x.five ? '5 GHz' : '2.4 GHz';
              const ssid = x.five && cfg['wifi.ssid5'] || cfg['wifi.ssid'] || '–';
              const ch = cfg[x.five ? 'wifi.chan5' : 'wifi.chan2'];
              const width = cfg[x.five ? 'wifi.width5' : 'wifi.width2'];
              const txp = cfg[x.five ? 'wifi.txp5' : 'wifi.txp2'];
              const enabled = cfg[x.five ? 'wifi.on5' : 'wifi.on2'] == '1';
              const b = isUp ? ['ok', 'STA Uplink'] : x.on ? ['ok', 'AP Active'] : enabled ? ['warn', 'Stopped'] : ['idle', 'Disabled'];
              return h('div', { class: 'wrow' },
                h('div', { class: 'whead' }, h('b', {}, band + ' (' + x.dev + ')'), badge(b[0], b[1])),
                h('div', { class: 'wmeta' },
                  isUp ? h('span', { class: 'soft' }, 'Used for repeater uplink.')
                    : [h('span', {}, 'SSID: ', h('b', {}, ssid)), h('span', {}, 'Ch: ', h('b', { class: 'mono' }, ch && ch != '0' ? ch : 'Auto')), width && h('span', {}, 'Width: ', h('b', { class: 'mono' }, width + ' MHz')), h('span', {}, 'TX: ', h('b', { class: 'mono' }, txp && txp != '0' ? txp + ' dBm' : 'Auto')), !x.on && enabled && x.why && h('span', { class: 'err' }, x.why)]));
            }),
            usteerPeers.length > 0 && h('div', { class: 'wrow' },
              h('div', { class: 'whead' }, h('b', {}, 'usteer Neighbors'), h('a', { href: '#usteer', class: 'small-link' }, usteerPeers.length + ' synced →')),
              h('div', { class: 'wmeta' }, usteerPeers.map(p => h('span', {}, h('b', {}, p.name || p.bssid), ' (ch ' + p.chan + ', ' + p.assoc + ' clients)')))))),
        card(h('span', { class: 'card-h' }, 'Associated Devices & Leases (' + onlineCount + ' online / ' + sorted.length + ' total)', h('a', { href: '#dev', class: 'small-link' }, 'Manage →')), devTable),
      ].filter(Boolean));
    };
    await draw();
    if (myGen === navGen) setPolling(draw);
  }],

  dev: ['Associated Devices', async () => {
    const d = await api('devices');
    const find = (k, m) => list(k).find(x => x[1].split('|')[0].toLowerCase() == m);
    d.sort((a, b) => b.on - a.on || (a.name || a.ip).localeCompare(b.name || b.ip));
    put(h('h1', {}, 'Associated Devices & DHCP Leases'), card(null, d.length ? d.map(x => {
      const n = find('dev', x.mac), f = find('host', x.mac), nm = n ? n[1].split('|')[1] : x.name || 'Unnamed device', off = n && n[1].split('|')[2] == '1';
      return h('details', { class: 'item' }, h('summary', {}, h('b', {}, nm), h('span', { class: 'mono' }, x.ip || x.ip6), h('span', {}, [x.guest && 'guest', x.on ? 'online' : 'idle', x.signal && x.signal + ' dBm', off && 'blocked'].filter(Boolean).join(', '))),
        dl({ 'MAC address': x.mac, IPv6: feat().ipv6 ? x.ip6 : '' }),
        inner([field('n', 'Hostname / Label', 'text', { value: nm, max: 32 }), field('b', 'Block internet access', 'check', { value: off ? '1' : '0' }), x.ip && field('f', 'Assign static lease ' + x.ip, 'check', { value: f ? '1' : '0' })], async v => {
          const c = { [n ? n[0] : free('dev')]: [x.mac, v.n, v.b].join('|') };
          if ('f' in v) { const s = f ? f[0] : free('host'); if (v.f == '1') c[s] = [x.mac, x.ip, (v.n.replace(/[^a-zA-Z0-9-]+/g, '-').replace(/^-+|-+$/g, '') || 'device').slice(0, 63)].join('|'); else if (f) c[s] = ''; }
          await save(c); show();
        }));
    }) : h('p', { class: 'help' }, 'No clients currently detected.')));
  }],

  usteer: ['usteer Roaming', async () => {
    const myGen = navGen;
    const box = h('div', {});
    put(h('div', { class: 'page-h' }, h('h1', {}, 'usteer Roaming Status'), h('a', { href: '#roam', class: 'small-link' }, 'Configure →')), box);
    const draw = async () => {
      st = await api('status');
      if (myGen !== navGen) return;
      const peers = st.usteer || [];
      const localNodes = (st.radios || []).filter(r => r.on);
      const hosts = [...new Set(peers.map(p => (p.name || p.bssid).split('.')[0]))];
      box.replaceChildren(
        cfg['wifi.usteer'] != '1' && h('p', { class: 'msg' }, 'usteer sync is disabled. Enable it under Network → Roaming & usteer (requires Dumb AP mode).'),
        st.mode != 'ap' && cfg['wifi.usteer'] == '1' && h('p', { class: 'msg' }, 'usteer UDP sync only runs in Dumb AP mode on the shared LAN.'),
        card('Remote hosts', hosts.length ? h('div', { class: 'tbl-wrap' }, h('table', { class: 'tbl' },
          h('thead', {}, h('tr', {}, h('th', {}, 'Host / AP'), h('th', {}, 'Radios'), h('th', {}, 'Clients'))),
          h('tbody', {}, hosts.map(hn => {
            const rs = peers.filter(p => (p.name || p.bssid).split('.')[0] == hn);
            return h('tr', {}, h('td', {}, h('b', {}, hn)), h('td', {}, rs.length), h('td', { class: 'mono' }, rs.reduce((a, b) => a + b.assoc, 0)));
          })))) : h('p', { class: 'help' }, 'No remote OpenWrt usteer hosts heard yet on UDP 16720.')),
        card('AP Nodes (Local & Remote)', h('div', { class: 'tbl-wrap' }, h('table', { class: 'tbl' },
          h('thead', {}, h('tr', {}, h('th', {}, 'AP'), h('th', {}, 'Interface'), h('th', {}, 'SSID'), h('th', {}, 'Ch / Freq'), h('th', {}, 'Load'), h('th', {}, 'Clients'), h('th', {}, 'Seen'))),
          h('tbody', {}, [
            ...localNodes.map(r => h('tr', {},
              h('td', {}, badge('ok', 'This AP')),
              h('td', { class: 'mono' }, r.dev),
              h('td', {}, r.five && cfg['wifi.ssid5'] || cfg['wifi.ssid']),
              h('td', { class: 'mono' }, cfg[r.five ? 'wifi.chan5' : 'wifi.chan2'] || 'Auto'),
              h('td', { class: 'mono' }, '–'),
              h('td', { class: 'mono' }, '–'),
              h('td', {}, 'local'))),
            ...peers.map(p => h('tr', {},
              h('td', {}, h('b', {}, (p.name || p.bssid).split('.')[0])),
              h('td', { class: 'mono' }, p.name || p.bssid),
              h('td', {}, p.ssid || '–'),
              h('td', { class: 'mono' }, 'ch ' + p.chan + ' (' + p.freq + ' MHz)'),
              h('td', { class: 'mono' }, p.load + '%'),
              h('td', { class: 'mono' }, p.assoc),
              h('td', { class: 'soft' }, (p.age || 0) + 's ago')))
          ])))));
    };
    await draw();
    if (myGen === navGen) setPolling(draw);
  }],

  log: ['System Log', async () => {
    const lg = await api('log');
    put(h('h1', {}, 'System Log'), card(null, h('pre', { class: 'log', tabindex: '0', 'aria-label': 'System log' }, lg.map(l => { const [t, ...r] = l.split(' '); return (t > 0 ? new Date(t * 1000).toLocaleTimeString() : 'boot+' + (-t - 1) + 's') + '  ' + r.join(' '); }).reverse().join('\n'))));
  }],

  diag: ['Diagnostics', () => {
    put(h('h1', {}, 'Diagnostics'),
      form('Export diagnostic report', [h('p', { class: 'help' }, 'Collects radio signal, link rates, CPU/memory load, and system logs into a plain text file. Includes SSIDs and MAC addresses, no passwords.')], async () => file('router-diagnosis.txt', (await api('diag')).text), 'Download report'));
  }],

  // === SYSTEM ===
  sys: ['System & Admin', async () => {
    hello.user ||= (await api('hello')).user;
    put(h('h1', {}, 'System & Administration'),
      settings('Identity', [field('sys.name', 'Hostname', 'text', { max: 63, help: 'Also reachable at hostname.lan.' })]),
      form('Administrator password', [field('user', 'Username', 'text', { value: hello.user, max: 32, auto: 'username' }), field('old', 'Current password', 'pass', { value: '', auto: 'current-password' }), field('password', 'New password', 'pass', { value: '', auto: 'new-password', help: 'Minimum 10 characters.' })], async (v, f) => { await api('passwd', v); hello.user = v.user || hello.user; f.reset(); f.elements.user.value = hello.user; note('Login credentials updated.'); }, 'Update login'));
  }],

  leds: ['LEDs', () => {
    const opt = [['auto', 'Auto (status)'], ['on', 'Always ON'], ['off', 'Always OFF']];
    put(h('h1', {}, 'Front-Panel LEDs'),
      settings('LED Configuration', [
        field('led.on', 'Enable front-panel LEDs (uncheck for night / stealth mode)', 'check'),
        h('div', { class: 'form-g' },
          field('led.power', 'Power (green)', opt),
          field('led.wlan2g', '2.4 GHz Wi-Fi (green)', opt),
          field('led.wlan5g', '5 GHz Wi-Fi (green)', opt),
          field('led.lan', 'LAN (green)', opt),
          field('led.wan', 'WAN / Internet (green / orange)', opt))
      ], 'LED settings applied.'),
      card('Verified Archer C64 v1.0 LED Mapping',
        h('table', { class: 'kv' },
          h('tr', {}, h('th', {}, 'green:power'), h('td', {}, 'Power (green)')),
          h('tr', {}, h('th', {}, 'green:wlan2g'), h('td', {}, '2.4 GHz (green)')),
          h('tr', {}, h('th', {}, 'green:wlan5g'), h('td', {}, '5 GHz (green)')),
          h('tr', {}, h('th', {}, 'green:lan'), h('td', {}, 'LAN (green)')),
          h('tr', {}, h('th', {}, 'green:wan'), h('td', {}, 'WAN / Internet (green)')),
          h('tr', {}, h('th', {}, 'orange:wan'), h('td', {}, 'WAN / Internet (orange)')))));
  }],

  procs: ['Processes', async () => {
    const box = h('div', {});
    put(h('div', { class: 'page-h' }, h('h1', {}, 'Processes'), h('button', { type: 'button', class: 'plain sm', onclick: show }, 'Refresh')), box);
    const sig = async (pid, s, label) => {
      if (s == 9 && !ask('Force kill (SIGKILL) PID ' + pid + '?')) return;
      await api('kill', { pid: '' + pid, sig: '' + s });
      note('Sent ' + label + ' to PID ' + pid);
      setTimeout(show, 300);
    };
    const rows = await api('procs');
    box.replaceChildren(card(null, h('div', { class: 'tbl-wrap' }, h('table', { class: 'tbl' },
      h('thead', {}, h('tr', {}, h('th', {}, 'PID'), h('th', {}, 'Command'), h('th', {}, 'Memory'), h('th', {}, 'State'), h('th', {}, 'Signal'))),
      h('tbody', {}, rows.map(p => h('tr', {},
        h('td', { class: 'mono' }, p.pid),
        h('td', { class: 'mono' }, p.cmd),
        h('td', { class: 'mono' }, p.rss ? p.rss + ' KB (' + p.mem_pct + '%)' : '–'),
        h('td', { class: 'soft' }, p.state),
        h('td', {}, p.pid > 1 ? h('div', { class: 'badges' },
          h('button', { type: 'button', class: 'plain sm', onclick: () => sig(p.pid, 1, 'SIGHUP') }, 'HUP'),
          h('button', { type: 'button', class: 'danger sm', onclick: () => sig(p.pid, 15, 'SIGTERM') }, 'Term'),
          h('button', { type: 'button', class: 'danger sm', onclick: () => sig(p.pid, 9, 'SIGKILL') }, 'Kill')) : badge('idle', 'init')))))))));
  }],

  startup: ['Startup', async () => {
    const svcs = await api('svcs');
    const act = async (name, a) => {
      await api('svcact', { name, act: a });
      note(a + ' sent to ' + name);
      setTimeout(show, 500);
    };
    const tog = async (key, cur) => {
      await save({ [key]: cur == '1' ? '0' : '1' });
      show();
    };
    const bgSvcs = [
      ['Adblock (daily lists)', 'dns.block', '#dns', true],
      ['Dynamic DNS (DDNS)', 'ddns.on', '#ddns', true],
      ['NTP Time Sync', 'ntp.on', '#time', true],
      ['Dropbear SSH', 'ssh.on', '#ssh', feat().ssh],
      ['WireGuard Server', 'wg.on', '#vpn', feat().wg],
      ['WireGuard VPN Client', 'vpn.on', '#vpn', feat().wg],
      ['Remote Mgmt Tunnel', 'mgmt.on', '#ssh', feat().wg],
      ['802.11r/k/v Roaming', 'wifi.roam', '#roam', feat().roam],
      ['usteer UDP Peer Sync', 'wifi.usteer', '#usteer', feat().roam],
      ['SQM Traffic Shaping', 'sqm.on', '#net', feat().sqm],
      ['Guest Wi-Fi', 'guest.on', '#wifi', true],
      ['Front-Panel LEDs', 'led.on', '#leds', true],
    ].filter(x => x[3]);
    put(h('h1', {}, 'Startup & Background Services'),
      card('Service Enable / Disable',
        h('p', { class: 'help' }, 'Quickly enable or disable background features. Wake on LAN runs on-demand (0 background RAM).'),
        h('div', { class: 'tbl-wrap' }, h('table', { class: 'tbl' },
          h('thead', {}, h('tr', {}, h('th', {}, 'Service'), h('th', {}, 'State'), h('th', {}, 'Action'))),
          h('tbody', {}, bgSvcs.map(([label, key, href]) => {
            const on = cfg[key] == '1';
            return h('tr', {},
              h('td', {}, h('a', { href }, h('b', {}, label))),
              h('td', {}, badge(on ? 'ok' : 'idle', on ? 'Enabled' : 'Disabled')),
              h('td', {}, h('button', { type: 'button', class: (on ? 'danger' : '') + ' sm', onclick: () => tog(key, cfg[key]) }, on ? 'Disable' : 'Enable')));
          }))))),
      card('Supervised Daemons (a8 init)', h('p', { class: 'help' }, 'Live child processes managed directly by a8.'),
        h('div', { class: 'tbl-wrap' }, h('table', { class: 'tbl' },
          h('thead', {}, h('tr', {}, h('th', {}, 'Daemon'), h('th', {}, 'PID'), h('th', {}, 'Restarts'), h('th', {}, 'State'), h('th', {}, 'Actions'))),
          h('tbody', {}, svcs.map(s => h('tr', {},
            h('td', { class: 'mono' }, h('b', {}, s.name)),
            h('td', { class: 'mono' }, s.pid || '–'),
            h('td', { class: 'mono' }, s.starts),
            h('td', {}, badge(s.up ? 'ok' : 'idle', s.up ? 'Running' : 'Stopped')),
            h('td', {}, h('div', { class: 'badges' },
              h('button', { type: 'button', class: 'plain sm', onclick: () => act(s.name, 'restart') }, 'Restart'),
              s.name != 'web' && s.up && h('button', { type: 'button', class: 'danger sm', onclick: () => act(s.name, 'stop') }, 'Stop'))))))))));
  }],

  cron: ['Scheduled Tasks', async () => {
    st = await api('status');
    const acts = [['reboot', 'Reboot router'], ['wifi_restart', 'Restart Wi-Fi'], ['blockget', 'Refresh Adblock lists'], ['ddns', 'Force DDNS update']];
    const items = list('cron');
    const f = (p, r) => [
      field('on', 'Enabled', 'check', { value: r ? p[0] : '1' }),
      h('div', { class: 'form-g' },
        field('hh', 'Hour (0–23, UTC)', 'num', { value: r ? p[1] : '4' }),
        field('mm', 'Minute (0–59)', 'num', { value: r ? p[2] : '5' })),
      field('act', 'Action', acts, { value: r ? p[3] : 'reboot' }),
    ];
    const mk = v => [v.on, v.hh, v.mm, v.act].join('|');
    const utcNow = st.synced ? new Date(st.time * 1000).toISOString().replace('T', ' ').slice(0, 16) + ' UTC' : 'waiting for NTP sync';
    put(h('h1', {}, 'Scheduled Tasks (Cron)'),
      card('Daily Tasks (built-in scheduler)',
        h('p', { class: 'help' }, 'Current router time: ', h('b', { class: 'mono' }, utcNow), '. Runs safe built-in actions only (no arbitrary shell execution).'),
        items.length ? h('div', { class: 'tbl-wrap' }, h('table', { class: 'tbl' },
          h('thead', {}, h('tr', {}, h('th', {}, 'Schedule'), h('th', {}, 'Action'), h('th', {}, 'Status'), h('th', {}, 'Edit'))),
          h('tbody', {}, items.map(([k, r]) => {
            const p = r.split('|');
            return h('tr', {},
              h('td', { class: 'mono' }, p[2].padStart(2, '0') + ' ' + p[1].padStart(2, '0') + ' * * *'),
              h('td', {}, p[3]),
              h('td', {}, badge(p[0] == '1' ? 'ok' : 'idle', p[0] == '1' ? 'Enabled' : 'Off')),
              h('td', {}, h('details', {}, h('summary', {}, 'Edit'), inner(f(p, r), async v => { await save({ [k]: mk(v) }); show(); }, h('button', { type: 'button', class: 'danger sm', onclick: async () => { await save({ [k]: '' }); show(); } }, 'Delete')))));
          })))) : h('p', { class: 'help' }, 'No scheduled tasks configured.'),
        h('details', { class: 'item' }, h('summary', {}, '+ Add scheduled task'), inner(f([], ''), async v => { await save({ [free('cron')]: mk(v) }); show(); }))));
  }],

  wol: ['Wake on LAN', () => {
    const items = list('wol');
    const out = h('p', { class: 'help', role: 'status' }, '');
    const wake = async mac => {
      out.textContent = 'Sending magic packet to ' + mac + '…';
      await api('wol', { mac });
      out.textContent = 'Magic packet sent to ' + mac + ' (UDP port 9 on br-lan).';
      note('WoL sent to ' + mac);
    };
    const f = (p, r) => [field('n', 'Host name', 'text', { value: r ? p[0] : '', max: 32, hint: 'e.g. nas' }), field('m', 'MAC address', 'text', { value: r ? p[1] : '', hint: 'aa:bb:cc:dd:ee:ff' })];
    put(h('h1', {}, 'Wake on LAN'),
      card('Wake on LAN Targets',
        h('p', { class: 'help' }, badge('idle', 'On-demand (no background service)'), ' Built-in UDP magic packet sender on br-lan port 9.'),
        items.length ? h('div', { class: 'tbl-wrap' }, h('table', { class: 'tbl' },
          h('thead', {}, h('tr', {}, h('th', {}, 'Name'), h('th', {}, 'MAC Address'), h('th', {}, 'Interface'), h('th', {}, 'Actions'))),
          h('tbody', {}, items.map(([k, r]) => {
            const p = r.split('|');
            return h('tr', {},
              h('td', {}, h('b', {}, p[0])),
              h('td', { class: 'mono' }, p[1]),
              h('td', { class: 'mono soft' }, 'br-lan'),
              h('td', {}, h('div', { class: 'badges' },
                h('button', { type: 'button', class: 'sm', onclick: () => wake(p[1]) }, 'Wake'),
                h('details', {}, h('summary', {}, 'Edit'), inner(f(p, r), async v => { await save({ [k]: [v.n, v.m].join('|') }); show(); }, h('button', { type: 'button', class: 'danger sm', onclick: async () => { await save({ [k]: '' }); show(); } }, 'Delete'))))));
          })))) : h('p', { class: 'help' }, 'No targets saved yet.'),
        h('details', { class: 'item' }, h('summary', {}, '+ Add target'), inner(f([], ''), async v => { await save({ [free('wol')]: [v.n, v.m].join('|') }); show(); })),
        out),
      form('Quick Wake (unsaved MAC)', [field('mac', 'MAC address', 'text', { value: '', hint: 'aa:bb:cc:dd:ee:ff' })], v => wake(v.mac), 'Send Magic Packet'));
  }],

  time: ['Time Sync', async () => {
    st = await api('status');
    const srvs = list('ntp.srv').map(x => x[1]).join('\n');
    const lines = (k, max) => v => { const w = v.split(/\s+/).filter(Boolean), o = {}; if (w.length > max) throw Error('Maximum ' + max + ' entries'); for (const x of list(k)) o[x[0]] = ''; w.forEach((x, i) => o[k + '.' + i] = x); return o; };
    const PRESETS = ['time.cloudflare.com', 'time.google.com', '162.159.200.1', '216.239.35.0'];
    put(h('h1', {}, 'Time Synchronization (NTP)'),
      card('Clock Status', h('div', { class: 'wmeta' },
        h('span', {}, 'State: ', badge(st.synced ? 'ok' : 'warn', st.synced ? 'Synced' : 'Waiting for NTP')),
        h('span', {}, 'System time: ', h('b', { class: 'mono' }, st.synced ? new Date(st.time * 1000).toLocaleString() : 'unsynced'))),
      h('div', { class: 'row' }, h('button', { type: 'button', class: 'sm', onclick: async () => { await api('ntpnow'); note('NTP sync triggered.'); setTimeout(show, 1500); } }, 'Sync now'))),
      form('SNTP Client Settings', [
        field('ntp.on', 'Enable NTP client', 'check'),
        field('ntp.dhcp', 'Use DHCP-advertised NTP servers', 'check'),
        field('s', 'NTP server candidates (max 4, IPv4 preferred for pre-DNS boot sync)', 'area', { value: srvs, help: 'One IP or hostname per line. Built-in Cloudflare/Google/NIST IPs are always used as fallback.' }),
        h('div', { class: 'presets' }, PRESETS.map(p => h('button', { type: 'button', class: 'plain sm', onclick: e => {
          const el = e.target.form.elements.s;
          const cur = el.value.split(/\s+/).filter(Boolean);
          if (!cur.includes(p)) { if (cur.length >= 4) return note('Maximum 4 NTP servers.'); el.value = [...cur, p].join('\n'); }
        } }, '+ ' + p)))
      ], v => save({ 'ntp.on': v['ntp.on'], 'ntp.dhcp': v['ntp.dhcp'], ...lines('ntp.srv', 4)(v.s) }, 'NTP settings saved.')));
  }],

  zram: ['ZRam', async () => {
    const z = await api('zram');
    const ratio = z.compr_b > 0 ? (z.orig_b / z.compr_b).toFixed(2) + '×' : '–';
    put(h('h1', {}, 'ZRam (Compressed RAM Swap)'),
      card('Live ZRam Status',
        h('table', { class: 'kv' },
          h('tr', {}, h('th', {}, 'State'), h('td', {}, z.active ? badge('ok', 'Active (/dev/zram0)') : badge('idle', 'Inactive'))),
          h('tr', {}, h('th', {}, 'Disk Size'), h('td', { class: 'mono' }, Math.round(z.disk_kb / 1024) + ' MB (' + z.disk_kb + ' kB)')),
          h('tr', {}, h('th', {}, 'Swap Used'), h('td', { class: 'mono' }, z.used_kb + ' kB')),
          h('tr', {}, h('th', {}, 'Data / Compressed'), h('td', { class: 'mono' }, size(z.orig_b) + ' → ' + size(z.compr_b) + ' (' + ratio + ')')),
          h('tr', {}, h('th', {}, 'RAM Consumed'), h('td', { class: 'mono' }, size(z.mem_b))),
          h('tr', {}, h('th', {}, 'Kernel Algos'), h('td', { class: 'mono' }, z.algos || 'none')))),
      settings('ZRam Configuration', [
        h('p', { class: 'help' }, 'Default kernel build enables 12 MB lzo-rle at PID 1 boot (fastest on Cortex-A7 without FPU; zstd is omitted to save flash). Changes are saved for reference / future boot scripts.'),
        field('zram.size', 'ZRam size (MB, 0–24)', 'num'),
        field('zram.algo', 'Compression algorithm', [['lzo-rle', 'lzo-rle (recommended)'], ['lzo', 'lzo']])
      ], 'ZRam settings saved.'));
  }],

  fwup: ['Backup / Flash Firmware', async () => {
    const up = h('div', {});
    put(h('h1', {}, 'Backup & Firmware Upgrade'),
      form('Flash firmware image', [h('p', {}, 'Installed version: ', h('b', { class: 'mono' }, hello.version)), h('label', { for: 'fw' }, 'Firmware file (.bin)'), h('input', { type: 'file', id: 'fw' }), up], async (v, f) => {
        const x = f.querySelector('#fw').files[0]; if (!x) throw Error('Select a firmware file first'); if (x.size > 4e6) throw Error('Image exceeds 4 MiB flash limit');
        up.replaceChildren(h('p', {}, 'Uploading and verifying checksum…')); let i;
        try { i = await api('upload', 0, x); } finally { up.replaceChildren(); }
        up.replaceChildren(form('Ready to flash: ' + i.version, [h('p', { class: i.signed ? 'good' : 'msg' }, i.signed ? 'Signature and checksum valid.' : 'Checksum valid, unsigned build. Proceed only if you compiled this image or are restoring stock firmware.'), !i.signed && field('unsigned', 'I trust this firmware image', 'check', { value: '0' }), field('password', 'Admin password', 'pass', { value: '', auto: 'current-password' })],
          async v2 => { await api('flash', v2); wait('Flashing firmware… (~2 min). Do not power off.'); }, 'Install firmware'));
      }, 'Upload & verify'),
      form('Export encrypted backup', [h('p', { class: 'help' }, 'Exports all settings encrypted with your backup password.'), field('password', 'Encryption password', 'pass', { value: '', auto: 'new-password' })], async v => file('router-backup.txt', (await api('backup', v)).data), 'Download backup'),
      form('Restore backup', [h('label', { for: 'bk' }, 'Backup file'), h('input', { type: 'file', id: 'bk' }), field('password', 'Backup password', 'pass', { value: '' })], async (v, f) => { const x = f.querySelector('#bk').files[0]; if (!x) throw Error('Select a backup file first'); if (x.size > 6e4) throw Error('Invalid backup file size'); await api('restore', { ...v, data: await x.text() }); wait('Restoring configuration…'); }, 'Restore'));
  }],

  ssh: ['SSH & Remote Access', async () => {
    st = await api('status');
    const m = (st.mgmt || [])[0], live = m && m.ago && m.ago < 200;
    put(h('h1', {}, 'SSH & Remote Management'),
      feat().ssh && form('Dropbear SSH', [h('p', { class: 'help' }, 'Key-based authentication only (user root), listening on LAN and optional management tunnel.'), field('ssh.on', 'Enable SSH', 'check'), field('k', 'Authorized SSH public keys', 'area', { value: list('ssh.key').map(x => x[1]).join('\n'), help: 'One OpenSSH public key per line (up to 4).' })], v => { const o = { 'ssh.on': v['ssh.on'] }; for (const x of list('ssh.key')) o[x[0]] = ''; v.k.split('\n').map(x => x.trim()).filter(Boolean).forEach((x, i) => o['ssh.key.' + i] = x); return save(o); }),
      feat().wg && form('Remote Management Tunnel', [h('p', { class: 'help' }, 'Outbound WireGuard tunnel to your management hub for remote SSH & upgrades (no LAN traffic routed).'), m && h('p', { class: live ? 'good' : 'err' }, live ? 'Connected' : 'No handshake yet'),
        field('mgmt.on', 'Enable remote tunnel', 'check'), field('mgmt.host', 'Hub endpoint (IP:port)', 'text', { hint: '203.0.113.5:51821', help: 'Use numeric IPv4 so it works even without DNS.' }), field('t', cfg['mgmt.peer'] ? 'Replace tunnel config' : 'Tunnel config', 'area', { value: '', help: TUN })],
        async v => { await save({ ...tunnel(v.t, v['mgmt.host']), 'mgmt.on': v['mgmt.on'] }); show(); }));
  }],

  pwr: ['Reboot / Reset', () => {
    put(h('h1', {}, 'Reboot & Factory Reset'),
      card('Reboot', h('p', { class: 'help' }, 'Restarts the router without erasing settings.'), h('div', { class: 'row' }, h('button', { onclick: async () => { if (ask('Reboot the router now?')) { await api('reboot'); wait('Rebooting…'); } } }, 'Reboot router'))),
      form('Factory reset', [h('p', { class: 'help' }, 'Erases all saved settings and returns to first-run setup.'), field('password', 'Admin password', 'pass', { value: '', auto: 'current-password' })], async v => { if (ask('Erase all settings and reset to factory defaults?')) { await api('factory', v); wait('Resetting to defaults…'); } }, 'Erase & reset'));
  }],

  // === SERVICES ===
  dns: ['DNS & Adblock', async () => {
    st = await api('status');
    const blockedList = await api('dnsblocked').catch(() => []);
    const cu = (cfg['dns.custom'] || '||').split('|'), m = field('dns.mode', 'Upstream DNS resolver', [['quad9', 'Quad9 (DoT, malware filtering)'], ['cloudflare', 'Cloudflare (DoT)'], ['google', 'Google (DoT)'], ['custom', 'Custom DNS / DoT'], ['isp', 'ISP DNS (unencrypted)']]);
    const c = h('div', {}, field('cip', 'Server IP', 'text', { value: cu[0] }), field('cn', 'TLS hostname (optional)', 'text', { value: cu[1], help: 'e.g. dns.example.net — leave empty for plain DNS.' }), field('cp', 'SPKI pin (optional)', 'text', { value: cu[2] }));
    const s = m.querySelector('select'), u = () => c.hidden = s.value != 'custom'; s.onchange = u; u();
    const urls = list('dns.list').map(x => x[1]).join('\n');
    const lines = (k, max) => v => { const w = v.split(/\s+/).filter(Boolean), o = {}; if (w.length > max) throw Error('Maximum ' + max + ' entries'); for (const x of list(k)) o[x[0]] = ''; w.forEach((x, i) => o[k + '.' + i] = x); return o; };
    const txt = k => list(k).map(x => x[1]).join('\n');
    const allowed = new Set(list('dns.allow').map(x => x[1].toLowerCase()));
    const ds = st.dns;
    const apIp = (st.wan && st.wan.ip) || (cfg['lan.ip'] || '').split('/')[0] || 'this AP';
    const apDnsBanner = cfg['sys.mode'] == 'ap' && (cfg['dns.ap'] == '1'
      ? h('div', { class: 'msg' },
          h('p', {}, h('b', {}, 'DNS-only + Adblock active in Dumb AP mode.'), ' DHCP stays off. Point clients or your main router\'s DHCP DNS option to ', h('b', { class: 'mono' }, apIp), '.'),
          h('div', { class: 'row' }, h('button', { type: 'button', class: 'danger sm', onclick: async () => { await save({ 'dns.ap': '0' }); show(); } }, 'Disable in AP mode')))
      : h('div', { class: 'msg' },
          h('p', {}, h('b', {}, 'Why DNS & Adblock are not running: '), 'This router is in Dumb AP mode, so dnsmasq, DoT, and blocklist syncing are paused by default because your main router handles DHCP/DNS.'),
          h('div', { class: 'row' }, h('button', { type: 'button', class: 'sm', onclick: async () => { await save({ 'dns.ap': '1' }); show(); } }, 'Enable anyway (DNS-only + Adblock)'))));
    put(h('h1', {}, 'DNS & Adblock'),
      apDnsBanner,
      card(h('span', { class: 'card-h' }, 'Adblock Status (built-in daily updater)', h('button', { type: 'button', class: (cfg['dns.block'] == '1' ? 'danger' : '') + ' sm', onclick: async () => { await save({ 'dns.block': cfg['dns.block'] == '1' ? '0' : '1' }); show(); } }, cfg['dns.block'] == '1' ? 'Disable' : 'Enable')), h('div', { class: 'wmeta' },
        h('span', {}, 'State: ', badge(cfg['dns.block'] == '1' ? (st.dns_ok ? 'ok' : 'warn') : 'idle', cfg['dns.block'] == '1' ? (st.dns_ok ? 'Active (updates daily)' : 'Enabled — awaiting sync') : 'Disabled')),
        ds && h('span', {}, 'Domains loaded: ', h('b', { class: 'mono' }, ds.names.toLocaleString())),
        ds && h('span', {}, 'Blocked / Total: ', h('b', { class: 'mono' }, ds.blocked + ' / ' + ds.total)),
        h('span', {}, 'Formats: ', h('b', {}, 'AdGuard, ABP, Hosts, Domains')))),
      form('Upstream DNS (dnsmasq + DoT)', [m, c, field('dns.force', 'Intercept LAN port 53 (force router DNS)', 'check')], v => save({ ...(v['dns.mode'] == 'custom' ? { 'dns.custom': [v.cip, v.cn, v.cp].join('|') } : {}), 'dns.mode': v['dns.mode'], 'dns.force': v['dns.force'] })),
      form('Ad & Tracker Blocklists', [
        field('dns.block', 'Enable DNS adblocking', 'check'),
        field('l', 'Blocklist URLs (HTTPS, max 4, updated every 24h)', 'area', { value: urls, help: 'One URL per line. Supports AdGuard (||domain^), hosts, and plain domain lists.' }),
        h('div', { class: 'presets' }, ADBLOCK_PRESETS.map(([label, url]) => h('button', { type: 'button', class: 'plain sm', onclick: e => {
          const el = e.target.form.elements.l;
          const cur = el.value.split(/\s+/).filter(Boolean);
          if (!cur.includes(url)) {
            if (cur.length >= 4) return note('Maximum 4 blocklists allowed.');
            el.value = [...cur, url].join('\n');
          }
        } }, '+ ' + label))),
        field('d', 'Custom blacklist (block domains)', 'area', { value: txt('dns.deny'), help: 'One domain per line (includes subdomains).' }),
        field('a', 'Custom whitelist (never block)', 'area', { value: txt('dns.allow') })
      ], v => save({ 'dns.block': v['dns.block'], ...lines('dns.list', 4)(v.l), ...lines('dns.deny', 64)(v.d), ...lines('dns.allow', 64)(v.a) })),
      card(h('span', { class: 'card-h' }, 'Recently Blocked Domains (last 50)', h('button', { type: 'button', class: 'plain sm', onclick: show }, 'Refresh')),
        blockedList.length ? h('div', { class: 'tbl-wrap' }, h('table', { class: 'tbl' },
          h('thead', {}, h('tr', {}, h('th', {}, 'Domain'), h('th', {}, 'Hits'), h('th', {}, 'Last Blocked'), h('th', {}, 'Whitelist'))),
          h('tbody', {}, blockedList.map(x => h('tr', {},
            h('td', { class: 'mono' }, x.domain),
            h('td', { class: 'mono' }, x.count),
            h('td', { class: 'soft' }, x.ts > 0 ? new Date(x.ts * 1000).toLocaleTimeString() : '–'),
            h('td', {}, allowed.has(x.domain.toLowerCase()) ? badge('ok', 'Whitelisted') : h('button', { type: 'button', class: 'plain sm', onclick: async () => {
              await api('dnsallow', { domain: x.domain });
              await load();
              note('Whitelisted ' + x.domain);
              show();
            } }, '+ Whitelist'))))))) : h('p', { class: 'help' }, 'No blocked DNS queries recorded yet.')));
  }],

  ddns: ['Dynamic DNS', async () => {
    st = await api('status');
    const dd = st.ddns;
    const state = cfg['ddns.on'] != '1' ? ['idle', 'Disabled'] : !dd || !dd.ran ? ['warn', 'Pending update'] : dd.ok ? ['ok', 'Updated OK'] : ['bad', 'Update failed'];
    const TEMPLATES = [
      ['DuckDNS', 'https://www.duckdns.org/update?domains=YOURDOMAIN&token=YOURTOKEN&ip=%IP%'],
      ['Dynv6', 'https://dynv6.com/api/update?hostname=YOURHOST.dynv6.net&token=YOURTOKEN&ipv4=%IP%'],
      ['FreeDNS', 'https://freedns.afraid.org/dynamic/update.php?YOURTOKEN'],
    ];
    put(h('h1', {}, 'Dynamic DNS (DDNS)'),
      card('Update Status', h('div', { class: 'wmeta' },
        h('span', {}, 'State: ', badge(state[0], state[1])),
        dd && dd.ip && h('span', {}, 'Last updated IP: ', h('b', { class: 'mono' }, dd.ip)),
        h('span', {}, 'Interval: ', h('b', {}, (cfg['ddns.int'] || '15') + ' min (instant on IP change)'))),
      h('div', { class: 'row' },
        h('button', { type: 'button', class: (cfg['ddns.on'] == '1' ? 'danger' : '') + ' sm', onclick: async () => { await save({ 'ddns.on': cfg['ddns.on'] == '1' ? '0' : '1' }); show(); } }, cfg['ddns.on'] == '1' ? 'Disable DDNS' : 'Enable DDNS'),
        h('button', { type: 'button', class: 'sm', onclick: async () => { await api('ddnsnow'); note('DDNS update queued (check System Log).'); } }, 'Update now'))),
      form('DDNS Webhook (HTTPS GET)', [
        field('ddns.on', 'Enable automated DDNS updates', 'check'),
        field('ddns.url', 'Update URL (secret, masked)', 'pass', { max: 200, help: 'HTTPS only. Token stays hidden after saving. Use %IP% as placeholder for current WAN IPv4.' }),
        h('div', { class: 'presets' }, TEMPLATES.map(([label, url]) => h('button', { type: 'button', class: 'plain sm', onclick: e => { e.target.form.elements['ddns.url'].value = url; e.target.form.elements['ddns.url'].type = 'text'; } }, label + ' template'))),
        field('ddns.int', 'Refresh interval (minutes, 5–1440)', 'num', { hint: '15' })
      ], v => save(changed(v), 'DDNS settings saved.')));
  }],

  vpn: ['WireGuard VPN', async () => {
    st = await api('status');
    const seen = k => { const s = (st.wg || []).find(x => x.key == k); return s && s.ago ? 'last handshake ' + ago(s.ago) + ' ago · RX ' + size(s.rx) + ' / TX ' + size(s.tx) : 'waiting for handshake'; };
    const peers = list('wg.peer'), v = (st.vpn || [])[0], out = h('div', {});
    put(h('h1', {}, 'WireGuard VPN'),
      card('Quick Service Toggle', h('div', { class: 'row' },
        h('button', { type: 'button', class: (cfg['wg.on'] == '1' ? 'danger' : '') + ' sm', onclick: async () => { await save({ 'wg.on': cfg['wg.on'] == '1' ? '0' : '1' }); show(); } }, cfg['wg.on'] == '1' ? 'Disable Server' : 'Enable Server'),
        h('button', { type: 'button', class: (cfg['vpn.on'] == '1' ? 'danger' : '') + ' sm', onclick: async () => { await save({ 'vpn.on': cfg['vpn.on'] == '1' ? '0' : '1' }); show(); } }, cfg['vpn.on'] == '1' ? 'Disable VPN Client' : 'Enable VPN Client'))),
      settings('WireGuard Server (Road Warrior)', [
        field('wg.on', 'Enable WireGuard server', 'check'),
        field('wg.port', 'Listen port (UDP)', 'num'),
        field('wg.host', 'Public hostname / DDNS', 'text', { hint: 'home.duckdns.org', help: 'Enter your DDNS hostname if your ISP IP changes. Configure automatic updates under Services → Dynamic DNS.' }),
        field('wg.ip', 'Tunnel subnet (CIDR)', 'text')
      ]),
      cfg['wg.on'] == '1' && [card('Authorized Peers', peers.length ? peers.map(([k, r]) => { const p = r.split('|'); return h('div', { class: 'item' }, h('b', {}, p[1]), h('p', { class: 'help' }, seen(p[2])), h('button', { class: 'danger sm', onclick: async () => { if (ask('Revoke peer ' + p[1] + '?')) { await save({ [k]: '' }); show(); } } }, 'Remove')); }) : h('p', { class: 'help' }, 'No peers configured yet.')),
        form('Add Peer', [field('name', 'Peer name', 'text', { value: '', max: 32 }), field('split', 'Split tunnel (LAN access only)', 'check', { value: '0' })], async x => {
          const r = await api('wgpeer', x); await load();
          out.replaceChildren(card('Peer ready: ' + x.name, h('p', { class: 'help' }, 'Scan in the WireGuard app. Private key is shown once.'), qr(r.conf), h('details', {}, h('summary', {}, 'Show config text'), h('pre', {}, r.conf)), h('button', { onclick: () => file(x.name.replace(/\W+/g, '-') + '.conf', r.conf) }, 'Download .conf'), h('button', { class: 'plain', onclick: show }, 'Done')));
          out.scrollIntoView();
        }, 'Generate peer'), out],
      form('WireGuard Client (Route LAN via VPN)', [v && h('p', { class: v.ago && v.ago < 200 ? 'good' : 'err' }, v.ago && v.ago < 200 ? 'Connected to ' + v.from : 'No handshake from VPN endpoint'), field('vpn.on', 'Enable VPN client', 'check'), field('vpn.all', 'Kill switch (route all traffic via VPN only)', 'check', { help: 'Blocks non-VPN egress if tunnel drops.' }), field('c', cfg['vpn.peer'] ? 'Replace WireGuard .conf' : 'Paste WireGuard .conf', 'area', { value: '' })], async v2 => {
        const c = { 'vpn.on': v2['vpn.on'], 'vpn.all': v2['vpn.all'] };
        if (v2.c) { const g = k => wg(v2.c, k); Object.assign(c, { 'vpn.key': g('PrivateKey'), 'vpn.ip': g('Address').split(',').map(a => a.trim()).map(a => a.includes('/') ? a : a + (a.includes(':') ? '/128' : '/32')).join(','), 'vpn.peer': g('PublicKey'), 'vpn.psk': g('PresharedKey'), 'vpn.host': g('Endpoint'), 'vpn.nets': g('AllowedIPs'), 'vpn.dns': g('DNS').split(',').map(a => a.trim()).filter(a => /^[\d.]+$|:/.test(a)).map(a => a + (a.includes(':') ? '/128' : '/32')).join(',') }); }
        await save(c); show();
      }));
  }],

  // === NETWORK ===
  prof: ['Profiles', async () => {
    const profs = await api('profiles').catch(() => []);
    const md = field('sys.mode', 'Active operating mode', [['router', 'Router / Wi-Fi Repeater (NAT)'], ['ap', 'Dumb AP (Ethernet bridge on main LAN)']], { help: 'Dumb AP bridges WAN + LAN onto 192.168.1.0/24 for seamless 802.11r/k/v + usteer roaming.' });
    const apProto = field('ap.proto', 'Management IP assignment', [['dhcp', 'DHCP client (recommended)'], ['static', 'Static IPv4']]);
    const apStatic = h('div', {}, field('lan.ip', 'IPv4 address (CIDR)', 'text', { hint: '192.168.1.2/24' }), field('ap.gw', 'Gateway', 'text', { hint: '192.168.1.1' }), field('ap.dns', 'DNS server', 'text', { hint: '192.168.1.1' }));
    const apBox = h('div', {}, pick(apProto, { static: apStatic }));
    const slotCards = [0, 1, 2].map(slot => {
      const pr = profs.find(x => x.slot == slot);
      return h('div', { class: 'pcard' },
        h('div', { class: 'pcard-h' }, h('b', {}, pr ? pr.name : 'Slot ' + (slot + 1) + ' (empty)'), badge(pr ? (pr.mode == 'ap' ? 'ok' : 'idle') : 'idle', pr ? (pr.mode == 'ap' ? 'Dumb AP' : pr.up_on == '1' ? 'Repeater' : 'Router') : 'Empty')),
        pr ? h('p', { class: 'help' }, 'SSID: ' + pr.ssid + ' · Country: ' + pr.country + (pr.up_on == '1' ? ' · Uplink: ' + pr.up_ssid : '') + (pr.roam == '1' ? ' · 11r/k/v' : ''))
          : h('p', { class: 'help' }, 'Save current mode, SSID, password, uplink, country, and roaming settings here.'),
        h('div', { class: 'row' },
          pr && h('button', { class: 'sm', onclick: async () => { if (ask('Apply saved profile "' + pr.name + '"?')) { await api('profapply', { slot: '' + slot }); await load(); note('Profile applied.'); show(); } } }, 'Apply'),
          pr && h('button', { class: 'danger sm', onclick: async () => { if (ask('Delete profile "' + pr.name + '"?')) { await api('profdel', { slot: '' + slot }); show(); } } }, 'Delete')));
    });
    put(h('h1', {}, 'Mode & Saved Profiles'),
      settings('Operating Mode', pick(md, { ap: apBox }), 'Mode updated.'),
      card('Saved Profiles (up to 3)', h('div', { class: 'pgrid' }, slotCards),
        inner([h('div', { class: 'form-g' },
          field('slot', 'Save current config to', [['0', 'Slot 1'], ['1', 'Slot 2'], ['2', 'Slot 3']], { value: '0' }),
          field('name', 'Profile name', 'text', { value: '', max: 32, hint: 'e.g. Home Dumb AP' }))],
        async v => { await api('profsave', v); note('Saved current settings to Slot ' + (+v.slot + 1) + '.'); show(); })));
  }],

  net: ['Interfaces', () => {
    const f = feat();
    const protos = [['dhcp', 'DHCP client'], f.pppoe && ['pppoe', 'PPPoE'], ['static', 'Static IPv4']].filter(Boolean);
    const p = field('wan.proto', 'Protocol', protos);
    const { wifi, pppoe, ...g } = parts();
    if (f.pppoe) g.pppoe = pppoe;
    const w = field('uplink.on', 'WAN uplink source', [['0', 'Ethernet (WAN port)'], ['1', 'Wi-Fi repeater (STA uplink)']]);
    const auxCard = settings('Routed Aux Port (e.g. NAS subnet)', [
      h('p', { class: 'help' }, 'Detaches one LAN port from br-lan with its own IPv4 subnet and forwards between br-lan and that port (works in Dumb AP mode too, e.g. lan2 → 192.168.50.1/24).'),
      field('aux.on', 'Enable routed aux port', 'check'),
      h('div', { class: 'form-g' },
        field('aux.port', 'Physical port', [['lan1', 'lan1'], ['lan2', 'lan2'], ['lan3', 'lan3'], ['lan4', 'lan4']]),
        field('aux.ip', 'Subnet IPv4 (CIDR)', 'text', { hint: '192.168.50.1/24' })),
      field('aux.masq', 'Masquerade LAN → Aux traffic (NAT)', 'check'),
      h('div', { class: 'form-g' },
        field('aux.alias', 'Alias IP on br-lan (optional DNAT)', 'text', { hint: '192.168.1.250' }),
        field('aux.target', 'DNAT target IP on aux port', 'text', { hint: '192.168.50.10' }))
    ], 'Aux port updated.');
    if (cfg['sys.mode'] == 'ap') {
      return put(h('h1', {}, 'Interfaces (WAN & LAN)'),
        card('Dumb AP Bridge Active',
          h('p', {}, 'WAN and LAN ports are bridged into br-lan. DHCP server, WAN NAT, and SQM are disabled in Dumb AP mode.'),
          h('div', { class: 'row' }, h('a', { href: '#prof', class: 'btn' }, 'Change mode or IP under Profiles →'))),
        auxCard);
    }
    put(h('h1', {}, 'Interfaces (WAN & LAN)'),
      settings('WAN Uplink', pick(w, { 1: wifi }), 'Uplink updated.'),
      auxCard,
      settings('WAN Protocol', [pick(p, g), f.ipv6 && field('wan.ip6', 'Enable IPv6 (DHCPv6-PD)', 'check'),
        h('details', {}, h('summary', {}, 'Advanced WAN'), field('wan.vlan', '802.1Q VLAN ID (0 = none)', 'num'), field('wan.mtu', 'MTU', 'num'), field('wan.mac', 'MAC override', 'text', { help: 'Leave blank for factory MAC.' }))]),
      form('LAN Interface & DHCP', [field('lan.ip', 'Router IPv4 (CIDR)', 'text', { help: 'Reopen UI at the new address after changing.' }), field('dhcp.on', 'Enable DHCP server', 'check'), field('dhcp.first', 'DHCP start offset', 'num'), field('dhcp.count', 'DHCP pool size', 'num')],
        async v => { const c = changed(v), m = c['lan.ip']; await save(c); if (m) moved(m); }),
      f.sqm && settings('SQM (CAKE Traffic Shaping)', [h('p', { class: 'help' }, 'Reduces bufferbloat. Set to ~90% of measured speed. Disables software flow offload while enabled.'), field('sqm.on', 'Enable SQM', 'check'), field('sqm.down', 'Download (kbit/s)', 'num'), field('sqm.up', 'Upload (kbit/s)', 'num')]));
  }],

  dhcp: ['DHCP & Static Leases', async () => {
    const d = await api('devices').catch(() => []);
    const leases = list('host');
    const f = (p, r) => [
      field('n', 'Hostname', 'text', { value: r ? p[2] : '', max: 63, hint: 'e.g. nas' }),
      field('m', 'MAC address', 'text', { value: r ? p[0] : '', hint: 'aa:bb:cc:dd:ee:ff' }),
      field('i', 'IPv4 address', 'text', { value: r ? p[1] : '', hint: cfg['lan.ip'].replace(/\d+\/.*/, '20') }),
    ];
    const mk = v => [v.m.toLowerCase(), v.i, (v.n.replace(/[^a-zA-Z0-9-]+/g, '-').replace(/^-+|-+$/g, '') || 'device').slice(0, 63)].join('|');
    const usedMacs = new Set(leases.map(x => x[1].split('|')[0].toLowerCase()));
    const known = d.filter(x => x.mac && x.ip && !usedMacs.has(x.mac.toLowerCase()));
    if (cfg['sys.mode'] == 'ap') {
      return put(h('h1', {}, 'DHCP & Static Leases'),
        card('Dumb AP Mode Active',
          h('p', {}, 'The DHCP server is disabled while in Dumb AP mode. Manage static IP reservations on your main router.'),
          h('div', { class: 'row' }, h('a', { href: '#prof', class: 'btn' }, 'Operating Mode →'))));
    }
    put(h('h1', {}, 'DHCP & Static Leases'),
      settings('DHCP Server (LAN)', [
        field('dhcp.on', 'Enable DHCP server', 'check'),
        h('div', { class: 'form-g' },
          field('dhcp.first', 'Start offset (last octet)', 'num', { help: 'e.g. 100 → .100' }),
          field('dhcp.count', 'Pool size (addresses)', 'num', { help: 'e.g. 150 → .100–.249' }),
          field('dhcp.lease', 'Lease time (seconds)', 'num', { help: 'Default: 43200 (12 hours).' })),
      ], 'DHCP settings saved.'),
      card('Static Leases (' + leases.length + ' / 32)',
        leases.length ? h('div', { class: 'tbl-wrap' }, h('table', { class: 'tbl' },
          h('thead', {}, h('tr', {}, h('th', {}, 'Hostname'), h('th', {}, 'MAC Address'), h('th', {}, 'IPv4 Address'), h('th', {}, 'Actions'))),
          h('tbody', {}, leases.map(([k, r]) => {
            const p = r.split('|');
            return h('tr', {},
              h('td', {}, h('b', {}, p[2])),
              h('td', { class: 'mono soft' }, p[0]),
              h('td', { class: 'mono' }, p[1]),
              h('td', {}, h('details', {}, h('summary', {}, 'Edit'), inner(f(p, r), async v => { await save({ [k]: mk(v) }); show(); }, h('button', { type: 'button', class: 'danger sm', onclick: async () => { await save({ [k]: '' }); show(); } }, 'Delete')))));
          })))) : h('p', { class: 'help' }, 'No static leases configured yet.'),
        h('details', { class: 'item' }, h('summary', {}, '+ Add static lease'),
          known.length > 0 && h('div', { class: 'presets' }, known.slice(0, 8).map(x => h('button', { type: 'button', class: 'plain sm', onclick: e => {
            const fm = e.target.closest('details').querySelector('form');
            fm.elements.n.value = (x.name || 'device').replace(/[^a-zA-Z0-9-]+/g, '-').slice(0, 32);
            fm.elements.m.value = x.mac;
            fm.elements.i.value = x.ip;
          } }, '+ ' + (x.name || x.ip)))),
          inner(f([], ''), async v => { await save({ [free('host')]: mk(v) }); show(); }))));
  }],

  wifi: ['Wireless', async () => {
    st = await api('status');
    const sec = [['mixed', 'WPA2/WPA3 Mixed (recommended)'], ['wpa3', 'WPA3-SAE only'], ['wpa2', 'WPA2-PSK (CCMP AES)']];
    put(h('h1', {}, 'Wireless'), wifiState(),
      settings('Primary Wireless Network', [
        h('div', { class: 'form-g' },
          field('wifi.ssid', 'SSID', 'text', { max: 32 }),
          field('wifi.sec', 'Security', sec),
          field('wifi.key', 'Passphrase', 'pass', { max: 63, help: '8–63 characters.' }),
          field('wifi.country', 'Regulatory domain', [['US', 'United States (US)'], ['IN', 'India (IN)'], ['DE', 'Germany / EU (DE)'], ['GB', 'United Kingdom (GB)'], ['CA', 'Canada (CA)'], ['AU', 'Australia (AU)'], ['JP', 'Japan (JP)']], { help: 'STA uplink and AP mode can use country-allowed DFS channels (52–144); AP waits ~60 s CAC before transmitting.' })),
        h('div', { class: 'form-g' },
          field('wifi.on2', 'Enable 2.4 GHz radio', 'check'),
          field('wifi.on5', 'Enable 5 GHz radio', 'check')),
        h('details', {}, h('summary', {}, 'Advanced Radio Settings'),
          h('div', { class: 'form-g' },
            field('wifi.ssid5', 'Separate 5 GHz SSID', 'text', { max: 32, help: 'Leave blank to use same SSID.' }),
            field('wifi.chan2', '2.4 GHz channel', [['0', 'Auto (recommended)'], ...[...Array(11)].map((_, i) => ['' + (i + 1), 'Channel ' + (i + 1)])], { help: 'Channels 1–3 can underperform on MT7626.' }),
            field('wifi.width2', '2.4 GHz width', [['20', '20 MHz'], ['40', '40 MHz']]),
            field('wifi.chan5', '5 GHz channel (AP)', [['0', 'Auto (recommended)'], ...['36', '40', '44', '48', '52', '56', '60', '64', '100', '104', '108', '112', '116', '120', '124', '128', '132', '136', '140', '144', '149', '153', '157', '161', '165'].map(c => [c, c >= 52 && c <= 144 ? 'Channel ' + c + ' (DFS)' : 'Channel ' + c])], { help: 'DFS channels (52–144) require ~60 s CAC before AP transmit starts.' }),
            field('wifi.width5', '5 GHz width', [['80', '80 MHz'], ['40', '40 MHz'], ['20', '20 MHz']]),
            field('wifi.txp2', '2.4 GHz TX power (dBm, 0 = auto)', 'num', { hint: '0', help: 'Limited to regulatory max. Lower (e.g. 16) to tune roaming overlap.' }),
            field('wifi.txp5', '5 GHz TX power (dBm, 0 = auto)', 'num', { hint: '0', help: 'Limited to regulatory max. 0 = automatic.' }),
            field('wifi.hide', 'Hide SSID', 'check'),
            field('wifi.radio', 'Enable wireless driver', 'check')))
      ], 'Wi-Fi restarted.'),
      settings('IoT Network (2.4 GHz, same LAN, WPA2-CCMP)', [h('p', { class: 'help' }, 'Bridged directly onto br-lan without 802.11r/k/v or PMF for legacy smart-home devices (e.g. MyHome_iot). Works in Dumb AP mode.'), field('iot.on', 'Enable IoT Wi-Fi', 'check'), field('iot.ssid', 'IoT SSID', 'text', { max: 32, hint: 'MyHome_iot' }), field('iot.key', 'IoT passphrase', 'pass', { max: 63 })]),
      settings('Guest Network', [h('p', { class: 'help' }, 'Isolated VLAN/bridge with internet access only (no LAN or admin access).'), field('guest.on', 'Enable guest Wi-Fi', 'check'), field('guest.ssid', 'Guest SSID', 'text', { max: 32 }), field('guest.key', 'Guest passphrase', 'pass', { max: 63 })]));
  }],

  roam: ['Roaming & usteer', () => {
    put(h('div', { class: 'page-h' }, h('h1', {}, 'Roaming & usteer'), h('a', { href: '#usteer', class: 'small-link' }, 'View Status →')),
      settings('802.11r / 802.11k / 802.11v Fast Roaming', [
        h('p', { class: 'help' }, 'Fast transition across APs sharing the same SSID, passphrase, and mobility domain (best in Dumb AP mode).'),
        h('div', { class: 'form-g' },
          field('wifi.roam', 'Enable 802.11r / k / v', 'check'),
          field('wifi.ft_ds', 'FT over DS (off = over-the-air)', 'check'),
          field('wifi.md', 'Mobility domain (4 hex chars)', 'text', { max: 4, hint: 'abcd' }),
          field('wifi.usteer', 'Sync with OpenWrt usteer (UDP 16720)', 'check', { help: 'View peers under Status → usteer Roaming.' }))
      ], 'Roaming settings saved. Wi-Fi restarted.'),
      settings('Advanced usteer Settings', [
        h('p', { class: 'help' }, 'Update interval, timeout, and SSID filter are live in the native UDP peer client. Steering thresholds are stored for compatibility (active BSS_TM kicks require hostapd ctrl_interface integration).'),
        h('div', { class: 'form-g' },
          field('wifi.usteer_int', 'Remote update interval (ms)', 'num', { help: 'Default: 2000 (OpenWrt default: 1000).' }),
          field('wifi.usteer_timeout', 'Remote node timeout (s)', 'num', { help: 'Default: 10.' }),
          field('wifi.usteer_ssid', 'SSID filter', 'text', { max: 32, help: 'Limit peer tracking to one SSID (blank = all).' }),
          field('wifi.usteer_max_nr', 'Max neighbor reports', 'num'),
          field('wifi.usteer_load', 'Load balancing threshold', 'num'),
          field('wifi.usteer_band_int', 'Band steering interval (ms)', 'num'),
          field('wifi.usteer_band_snr', 'Band steering min SNR (dBm)', 'text', { hint: '-60' }),
          field('wifi.usteer_min_conn', 'Min connect SNR (dBm)', 'text', { hint: '0' }),
          field('wifi.usteer_min_snr', 'Min SNR (dBm)', 'text', { hint: '0' }),
          field('wifi.usteer_roam_trig', 'Roam trigger SNR (dBm)', 'text', { hint: '0' }),
          field('wifi.usteer_scan', 'Roam scan SNR (dBm)', 'text', { hint: '-60' }),
          field('wifi.usteer_diff', 'Signal diff threshold (dB)', 'num', { hint: '6' }),
          field('wifi.usteer_probe', 'Probe steering', 'check'))
      ], 'usteer settings saved.'));
  }],

  fw: ['Firewall', async () => {
    st = await api('status');
    const pr = [['tcp', 'TCP'], ['udp', 'UDP'], ['both', 'TCP + UDP']];
    const zones = [
      ['lan', 'z-lan', cfg['sys.mode'] == 'ap' ? 'br-lan (bridge)' : 'wan', cfg['sys.mode'] == 'ap' ? 'z-lan' : 'z-wan', 'accept', 'accept', cfg['sys.mode'] == 'ap' ? 'bridge' : 'accept', false],
      cfg['guest.on'] == '1' && ['guest', 'z-guest', 'wan', 'z-wan', 'reject', 'accept', 'accept', false],
      ['wan', 'z-wan', 'REJECT', 'z-rej', 'reject', 'accept', 'drop', cfg['sys.mode'] != 'ap'],
    ].filter(Boolean);
    const rules = (k, title, help, f, head, mk) => card(title, h('p', { class: 'help' }, help),
      list(k).length ? h('div', { class: 'tbl-wrap' }, h('table', { class: 'tbl' },
        h('thead', {}, h('tr', {}, h('th', {}, 'Name'), h('th', {}, 'Match'), h('th', {}, 'Action'))),
        h('tbody', {}, list(k).map(([key, r]) => {
          const p = r.split('|');
          return h('tr', {},
            h('td', {}, h('b', {}, p[1]), ' ', badge(p[0] == '1' ? 'ok' : 'idle', p[0] == '1' ? 'On' : 'Off')),
            h('td', { class: 'mono' }, head(p)),
            h('td', {}, h('details', {}, h('summary', {}, 'Edit'), inner(f(p, r), async v => { await save({ [key]: mk(v) }); show(); }, h('button', { type: 'button', class: 'danger sm', onclick: async () => { await save({ [key]: '' }); show(); } }, 'Delete')))));
        })))) : h('p', { class: 'help' }, 'No rules defined.'),
      h('details', { class: 'item' }, h('summary', {}, '+ Add rule'), inner(f([], ''), async v => { await save({ [free(k)]: mk(v) }); show(); })));
    put(h('h1', {}, 'Firewall – Zones & Rules'),
      st.mode == 'ap' && h('p', { class: 'msg' }, 'Dumb AP mode active: LAN & WAN are bridged together without NAT or forwarding.'),
      card('General Settings',
        h('table', { class: 'kv' },
          h('tr', {}, h('th', {}, 'SYN-flood protection'), h('td', {}, badge('ok', 'Enabled'))),
          h('tr', {}, h('th', {}, 'Drop invalid packets'), h('td', {}, badge('ok', 'Enabled'))),
          h('tr', {}, h('th', {}, 'Default Policies'), h('td', { class: 'badges' }, badge('idle', 'Input: reject'), badge('ok', 'Output: accept'), badge('idle', 'Forward: reject'))),
          h('tr', {}, h('th', {}, 'Flow Offloading'), h('td', {}, st.offload ? badge('ok', 'Software offload active') : badge('warn', st.mode == 'ap' ? 'N/A (Dumb AP bridge)' : 'Off (SQM or PPPoE active)')))),
        inner([field('fw.ping', 'Allow ICMP ping from WAN', 'check')], v => save(changed(v)))),
      card('Zones', h('div', { class: 'tbl-wrap' }, h('table', { class: 'tbl' },
        h('thead', {}, h('tr', {}, h('th', {}, 'Zone ⇒ Forwardings'), h('th', {}, 'Input'), h('th', {}, 'Output'), h('th', {}, 'Forward'), h('th', {}, 'Masquerade'))),
        h('tbody', {}, zones.map(([zn, zc, fn, fc, inp, outp, fwd, masq]) => h('tr', {},
          h('td', {}, h('div', { class: 'zflow' }, h('span', { class: 'ztag ' + zc }, zn), '⇒', h('span', { class: 'ztag ' + fc }, fn))),
          h('td', {}, badge(inp == 'accept' ? 'ok' : 'idle', inp)),
          h('td', {}, badge(outp == 'accept' ? 'ok' : 'idle', outp)),
          h('td', {}, badge(fwd == 'accept' || fwd == 'bridge' ? 'ok' : 'idle', fwd)),
          h('td', {}, masq ? badge('ok', 'ON') : badge('idle', 'OFF')))))))),
      cfg['sys.mode'] != 'ap' && rules('fwd', 'Port Forwards', 'Forward inbound WAN ports to a LAN device.', (p, r) => [field('on', 'Enable', 'check', { value: r ? p[0] : '1' }), field('n', 'Name', 'text', { value: p[1], max: 32 }), field('p', 'Protocol', pr, { value: p[2] || 'tcp' }), field('o', 'External port(s)', 'text', { value: p[3], hint: '8080 or 5000-5010' }), field('i', 'Internal IP', 'text', { value: p[4], hint: cfg['lan.ip'].replace(/\d+\/.*/, '20') }), field('t', 'Internal port', 'num', { value: p[5] && p[5] != '0' ? p[5] : '', help: 'Blank = same as external.' })], p => p[2] + ' ' + p[3] + ' → ' + p[4], v => [v.on, v.n, v.p, v.o, v.i, v.t || '0'].join('|')),
      cfg['sys.mode'] != 'ap' && feat().ipv6 && rules('hole', 'IPv6 Traffic Rules', 'Allow inbound IPv6 traffic to a LAN host.', (p, r) => [field('on', 'Enable', 'check', { value: r ? p[0] : '1' }), field('n', 'Name', 'text', { value: p[1], max: 32 }), field('p', 'Protocol', pr, { value: p[2] || 'tcp' }), field('o', 'Port', 'text', { value: p[3] }), field('i', 'IPv6 address', 'text', { value: p[4] })], p => p[2] + ' ' + p[3] + ' → ' + p[4], v => [v.on, v.n, v.p, v.o, v.i].join('|')));
  }],
};

// --- OpenWrt LuCI top-bar menu tree -----------------------------------------------------------
const MENUS = [
  ['Status', ['home', 'dev', 'usteer', 'log', 'diag']],
  ['System', ['sys', 'time', 'zram', 'leds', 'procs', 'startup', 'cron', 'fwup', 'ssh', 'pwr']],
  ['Services', ['dns', 'ddns', 'wol', 'vpn']],
  ['Network', ['prof', 'net', 'dhcp', 'wifi', 'roam', 'fw']],
];
const closeMenus = () => document.querySelectorAll('.menu.open').forEach(m => m.classList.remove('open'));
function renderNav(active) {
  $('nav').replaceChildren(...MENUS.map(([label, keys]) => {
    const items = keys.filter(pageOk);
    if (!items.length) return false;
    const isAct = items.includes(active);
    const wrap = h('div', { class: 'menu' + (isAct ? ' active' : '') });
    const btn = h('button', { type: 'button', class: 'menu-btn', 'aria-expanded': 'false', onclick: e => {
      e.stopPropagation();
      const was = wrap.classList.contains('open');
      closeMenus();
      if (!was) { wrap.classList.add('open'); btn.setAttribute('aria-expanded', 'true'); }
    } }, label + ' ▾');
    const drop = h('div', { class: 'menu-drop' }, items.map(k => h('a', { href: '#' + k, 'aria-current': k == active ? 'page' : null, onclick: closeMenus }, pages[k][0])));
    wrap.append(btn, drop);
    return wrap;
  }).filter(Boolean));
}
document.addEventListener('click', closeMenus);

// --- QR code (byte mode, error level L, versions 1-20) ----------------------------------------
function qr(text) {
  const b = [...new TextEncoder().encode(text)], EC = [7, 10, 15, 20, 26, 18, 20, 24, 30, 18, 20, 24, 26, 30, 22, 24, 28, 30, 28, 28], BL = [1, 1, 1, 1, 1, 2, 2, 2, 2, 4, 4, 4, 4, 4, 6, 6, 6, 6, 7, 8];
  const raw = v => { let r = (16 * v + 128) * v + 64; if (v > 1) { const a = Math.floor(v / 7) + 2; r -= (25 * a - 10) * a - 55; if (v > 6) r -= 36; } return r >> 3; };
  let v = 1; while (v <= 20 && raw(v) - EC[v - 1] * BL[v - 1] < b.length + (v > 9 ? 3 : 2)) v++;
  if (v > 20) return h('p', {}, 'Too long for a QR code; use the text.');
  const n = 17 + 4 * v, ec = EC[v - 1], bl = BL[v - 1], cap = raw(v) - ec * bl, bits = [];
  const push = (x, k) => { while (k--) bits.push(x >> k & 1); };
  push(4, 4); push(b.length, v > 9 ? 16 : 8); b.forEach(x => push(x, 8)); push(0, Math.min(4, cap * 8 - bits.length)); while (bits.length % 8) bits.push(0);
  const d = []; for (let i = 0; i < bits.length; i += 8) d.push(parseInt(bits.slice(i, i + 8).join(''), 2)); for (let p = 236; d.length < cap; p ^= 253) d.push(p);
  const mul = (x, y) => { let z = 0; for (let i = 7; i >= 0; i--) { z = z << 1 ^ (z >> 7) * 285; z ^= (y >> i & 1) * x; } return z; };
  let g = Array(ec).fill(0), r = 1; g[ec - 1] = 1; for (let i = 0; i < ec; i++) { for (let j = 0; j < ec; j++) g[j] = mul(g[j], r) ^ (g[j + 1] || 0); r = mul(r, 2); }
  const short = bl - raw(v) % bl, len = Math.floor(raw(v) / bl) - ec, D = [], E = [];
  for (let i = 0, k = 0; i < bl; i++) { const c = d.slice(k, k += len + (i >= short)), e = Array(ec).fill(0); for (const x of c) { const f = x ^ e.shift(); e.push(0); g.forEach((y, j) => e[j] ^= mul(y, f)); } D.push(c); E.push(e); }
  const all = []; for (let i = 0; i <= len; i++) for (const c of D) if (i < c.length) all.push(c[i]); for (let i = 0; i < ec; i++) for (const e of E) all.push(e[i]);
  const m = [...Array(n)].map(() => Array(n).fill(0)), fix = m.map(x => x.slice());
  const set = (x, y, c) => { if (x >= 0 && y >= 0 && x < n && y < n) { m[y][x] = +c; fix[y][x] = 1; } };
  for (let i = 0; i < n; i++) { set(6, i, i % 2 == 0); set(i, 6, i % 2 == 0); }
  for (const [x, y] of [[3, 3], [n - 4, 3], [3, n - 4]]) for (let i = -4; i < 5; i++) for (let j = -4; j < 5; j++) { const q = Math.max(Math.abs(i), Math.abs(j)); set(x + i, y + j, q != 2 && q != 4); }
  if (v > 1) { const a = Math.floor(v / 7) + 2, s = Math.ceil((v * 4 + 4) / (a * 2 - 2)) * 2, P = [6]; for (let p = n - 7; P.length < a; p -= s) P.splice(1, 0, p); P.forEach((x, i) => P.forEach((y, j) => { if (!(i == 0 && j == 0 || i == 0 && j == a - 1 || i == a - 1 && j == 0)) for (let k = -2; k < 3; k++) for (let l = -2; l < 3; l++) set(x + k, y + l, Math.max(Math.abs(k), Math.abs(l)) != 1); })); }
  const fmt = k => { let x = 8 | k, y = x; for (let i = 0; i < 10; i++) y = y << 1 ^ (y >> 9) * 1335; x = (x << 10 | y) ^ 21522; const t = i => x >> i & 1; for (let i = 0; i < 6; i++) set(8, i, t(i)); set(8, 7, t(6)); set(8, 8, t(7)); set(7, 8, t(8)); for (let i = 9; i < 15; i++) set(14 - i, 8, t(i)); for (let i = 0; i < 8; i++) set(n - 1 - i, 8, t(i)); for (let i = 8; i < 15; i++) set(8, n - 15 + i, t(i)); set(8, n - 8, 1); };
  fmt(0);
  if (v > 6) { let y = v; for (let i = 0; i < 12; i++) y = y << 1 ^ (y >> 11) * 7973; y |= v << 12; for (let i = 0; i < 18; i++) { const a = n - 11 + i % 3, c = Math.floor(i / 3); set(a, c, y >> i & 1); set(c, a, y >> i & 1); } }
  let k = 0; for (let x = n - 1; x > 0; x -= 2) { if (x == 6) x = 5; for (let i = 0; i < n; i++) for (let j = 0; j < 2; j++) { const X = x - j, Y = (x + 1 & 2) == 0 ? n - 1 - i : i; if (!fix[Y][X] && k < all.length * 8) { m[Y][X] = all[k >> 3] >> (7 - (k & 7)) & 1; k++; } } }
  const F = [(x, y) => (x + y) % 2, (x, y) => y % 2, x => x % 3, (x, y) => (x + y) % 3, (x, y) => (Math.floor(x / 3) + Math.floor(y / 2)) % 2, (x, y) => x * y % 2 + x * y % 3, (x, y) => (x * y % 2 + x * y % 3) % 2, (x, y) => ((x + y) % 2 + x * y % 3) % 2];
  let best, low = 1 / 0;
  F.forEach((f, q) => { const t = m.map((r, y) => r.map((c, x) => fix[y][x] ? c : c ^ (f(x, y) == 0))); let s = 0; for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) { if (x > 3 && [1, 2, 3, 4].every(i => t[y][x - i] == t[y][x])) s++; if (y > 3 && [1, 2, 3, 4].every(i => t[y - i][x] == t[y][x])) s++; if (x && y && t[y][x] == t[y - 1][x] && t[y][x] == t[y][x - 1] && t[y][x] == t[y - 1][x - 1]) s += 3; } if (s < low) { low = s; best = [q, t]; } });
  best[1].forEach((r, y) => m[y] = r); fmt(best[0]);
  const s = svg('svg', { viewBox: `-4 -4 ${n + 8} ${n + 8}`, class: 'qr', role: 'img', 'aria-label': 'WireGuard configuration QR code', 'shape-rendering': 'crispEdges' },
    svg('path', { d: m.map((r, y) => r.map((c, x) => c ? `M${x} ${y}h1v1h-1z` : '').join('')).join('') }));
  return s;
}

// --- startup, login, onboarding ---------------------------------------------------------------
async function show() {
  const myGen = ++navGen;
  setPolling(null); last = null; closeMenus();
  const k = location.hash.slice(1), p = pages[k] && pageOk(k) ? k : 'home';
  renderNav(p);
  document.title = pages[p][0] + ' – ' + hello.name;
  try { await pages[p][1](); } catch (e) { if (cfg && myGen === navGen) put(h('p', { class: 'msg bad', role: 'alert' }, e.message), h('button', { onclick: show }, 'Retry')); }
}
const enter = async () => { await load(); st = await api('status'); updateLiveBtn(); $('top').hidden = false; $('name').textContent = hello.name = cfg['sys.name'] || 'router'; await show(); $('main').focus(); };
function login() {
  ++navGen; setPolling(null); $('top').hidden = true;
  put(h('h1', {}, hello.name || 'Router'), form('Sign in', [field('user', 'Username', 'text', { value: '', max: 32, auto: 'username' }), field('password', 'Password', 'pass', { value: '', auto: 'current-password' })], async v => { await api('login', v); hello.user = v.user; await enter(); }, 'Sign in'));
  $('main').querySelector('input').focus();
}
function setup() {
  const f = feat();
  const srcs = [['dhcp', 'Ethernet (WAN DHCP)'], f.pppoe && ['pppoe', 'Ethernet (PPPoE)'], ['static', 'Ethernet (Static IPv4)'], ['wifi', 'Wi-Fi repeater (STA uplink)']].filter(Boolean);
  const src = field('src', 'Internet uplink', srcs, { value: 'dhcp', help: 'You can also switch to Dumb AP (Ethernet bridge) after setup.' });
  const far = field('far', 'Enable remote management tunnel', 'check', { value: '0', help: 'Optional outbound WireGuard tunnel for remote SSH.' }), t = h('div', { hidden: true }, field('text', 'Tunnel config', 'area', { value: '', help: TUN }), field('host', 'Hub IP:port override', 'text', { value: '', hint: '203.0.113.5:51821' }));
  far.querySelector('input').onchange = e => t.hidden = !e.target.checked;
  const part = (title, ...kids) => h('fieldset', {}, h('legend', {}, title), kids);
  const setupParts = parts(); if (!f.pppoe) delete setupParts.pppoe;
  put(h('h1', {}, 'Initial Setup'), h('p', { class: 'help' }, 'Forwarding stays disabled until setup finishes. All settings can be changed later.'),
    form('Configure your router', [
      part('1. Admin account', field('user', 'Username', 'text', { value: 'admin', max: 32, auto: 'username' }), field('password', 'Password', 'pass', { value: '', auto: 'new-password', help: 'Minimum 10 characters.' }), field('again', 'Confirm password', 'pass', { value: '', auto: 'new-password' })),
      part('2. WAN / Uplink', pick(src, setupParts)),
      part('3. Wireless network', field('ssid', 'SSID', 'text', { value: '', max: 32, hint: 'MyWiFi' }), field('key', 'Passphrase', 'pass', { value: '', max: 63, auto: 'new-password', help: '8–63 characters, distinct from admin password.' })),
      f.wg && part('4. Remote management (optional)', far, t)],
      async v => {
        if (v.password != v.again) throw Error('Passwords do not match');
        const of = p => Object.fromEntries(Object.entries(v).filter(([k, x]) => k.startsWith(p) && x));
        const net = v.src == 'wifi' ? { 'uplink.on': '1', ...of('uplink.') } : v.src == 'dhcp' ? {} : { 'wan.proto': v.src, ...(v.src == 'pppoe' ? { 'wan.user': v['wan.user'], 'wan.pass': v['wan.pass'] } : { 'wan.ip': v['wan.ip'], 'wan.gw': v['wan.gw'], 'wan.dns1': v['wan.dns1'], 'wan.dns2': v['wan.dns2'] }) };
        if (v.far == '1' && !v.text) throw Error('Paste a tunnel config or disable remote management');
        await api('setup', { user: v.user, password: v.password, ssid: v.ssid, key: v.key, ...net, ...(v.far == '1' ? { ...tunnel(v.text, v.host), 'mgmt.on': '1' } : {}) });
        hello.user = v.user || 'admin';
        wait('Setup complete.', h('span', {}, 'Connect to ', h('b', {}, v.ssid || 'your Wi-Fi'), ' and reopen ', h('a', { href: location.origin + '/' }, location.origin), '.'), 4000);
      }, 'Complete setup'));
}
async function start() {
  try { hello = await api('hello'); } catch (e) { return put(h('p', { class: 'msg bad' }, e.message), h('button', { onclick: start }, 'Retry')); }
  document.title = hello.name || 'Router';
  if (!hello.setup) setup(); else if (hello.in) enter(); else login();
}
$('live').onclick = () => {
  liveOn = !liveOn;
  try { localStorage.setItem('a8_live', liveOn ? '1' : '0'); } catch {}
  updateLiveBtn();
  if (liveOn && pollFn) { const g = navGen; pollFn().catch(() => {}).finally(() => { if (g === navGen) schedulePoll(g); }); note('Live updates ON.'); }
  else { stopPolling(); note('Live updates paused.'); }
};
document.addEventListener('visibilitychange', () => {
  if (document.hidden) stopPolling();
  else if (liveOn && pollFn) { const g = navGen; pollFn().catch(() => {}).finally(() => { if (g === navGen) schedulePoll(g); }); }
});
$('out').onclick = async () => { await api('logout').catch(() => {}); cfg = null; hist = []; devs = []; login(); };
onhashchange = () => { if (cfg) show(); };
start();
