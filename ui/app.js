(() => {
  'use strict';

  // ---------------------------------------------------------------- helpers
  const TOKEN = new URLSearchParams(location.search).get('token') || sessionStorage.getItem('adb_token') || '';
  if (TOKEN) sessionStorage.setItem('adb_token', TOKEN);

  const $ = (sel, root = document) => root.querySelector(sel);
  const $$ = (sel, root = document) => [...root.querySelectorAll(sel)];
  const esc = (v) => String(v ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  // Locale-aware number formatting so sizes read naturally worldwide.
  let NUM = null;
  try {
    NUM = new Intl.NumberFormat(undefined, { maximumFractionDigits: 1 });
  } catch { NUM = null; }
  let NUM2 = null;
  try {
    NUM2 = new Intl.NumberFormat(undefined, { minimumFractionDigits: 2, maximumFractionDigits: 2 });
  } catch { NUM2 = null; }
  const fmtNum = (n, digits = 1) => {
    if (digits === 2 && NUM2) return NUM2.format(n);
    if (NUM) return NUM.format(n);
    return n.toFixed(digits);
  };
  const fmtBytes = (n) => {
    if (!Number.isFinite(n)) return '';
    if (n < 1024) return `${n} B`;
    if (n < 1048576) return `${fmtNum(n / 1024, 1)} KB`;
    if (n < 1073741824) return `${fmtNum(n / 1048576, 1)} MB`;
    return `${fmtNum(n / 1073741824, 2)} GB`;
  };

  function authHeaders(extra) {
    const h = { ...(extra || {}) };
    if (TOKEN) h['Authorization'] = `Bearer ${TOKEN}`;
    return h;
  }

  async function api(path, options = {}) {
    const opts = { ...options, headers: authHeaders(options.headers) };
    if (opts.body && typeof opts.body === 'string') opts.headers['Content-Type'] = 'application/json';
    try {
      const res = await fetch(path, opts);
      let data = null;
      try { data = await res.json(); } catch { data = null; }
      if (!data) data = { ok: false, error: `HTTP ${res.status}` };
      if (!res.ok && data.error === undefined) data.error = `HTTP ${res.status}`;
      return data;
    } catch (e) {
      return { ok: false, error: String((e && e.message) || e) };
    }
  }

  function wsUrl(path) {
    const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
    const sep = path.includes('?') ? '&' : '?';
    return `${proto}//${location.host}${path}${TOKEN ? `${sep}token=${encodeURIComponent(TOKEN)}` : ''}`;
  }

  function toast(message, kind = '') {
    const el = document.createElement('div');
    el.className = `toast ${kind}`;
    el.innerHTML = `<span class="toast-mark">${kind === 'ok' ? '✓' : kind === 'err' ? '!' : '•'}</span><span>${esc(message)}</span>`;
    $('#toasts').appendChild(el);
    setTimeout(() => {
      el.style.opacity = '0';
      el.style.transition = 'opacity .25s';
      setTimeout(() => el.remove(), 280);
    }, kind === 'err' ? 6500 : 3500);
  }

  // ---------------------------------------------------------------- state
  const S = {
    adb: { ready: false, path: null, version: null, server: false, downloading: false, error: null },
    devices: [],
    selected: null,
    tab: 'overview',
    overview: null,
    stats: null,
    statsLoading: false,
    files: { path: '/sdcard', entries: [], loading: false, error: null },
    logs: { ws: null, serial: null, lines: [], pending: '', paused: false, level: 'all', search: '', status: 'idle', count: 0 },
    modalData: null,
    appMenu: null,
    packages: { kind: 'user', items: [], loading: false, error: null, confirm: null, busy: null },
    apk: null,
    job: null,
    uploading: false,
    modal: null,
    connTab: 'connect',
    connResult: null,
    saved: [],
    disco: { loading: false, items: [], error: null },
    eventsWs: null,
    shell: { ws: null, term: null, fit: null, serial: null, status: 'idle', size: null },
  };

  const ICONS = {
    phone: '<svg viewBox="0 0 24 24" width="22" height="22"><rect x="6" y="2.5" width="12" height="19" rx="3" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M10.5 18.5h3" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/></svg>',
    apk: '<svg viewBox="0 0 24 24" width="20" height="20"><path d="M12 3v11m0 0l-4-4m4 4l4-4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/><path d="M4 16v3a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-3" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/></svg>',
    file: '<svg viewBox="0 0 24 24" width="20" height="20"><path d="M6 2.8h8l4 4V20a1.2 1.2 0 0 1-1.2 1.2H6A1.2 1.2 0 0 1 4.8 20V4A1.2 1.2 0 0 1 6 2.8z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/><path d="M14 2.8v4h4" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/></svg>',
    wifi: '<svg viewBox="0 0 24 24" width="12" height="12"><path d="M3 9.5a13 13 0 0 1 18 0M6.5 13a8 8 0 0 1 11 0M10 16.4a3.2 3.2 0 0 1 4 0" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"/><circle cx="12" cy="19.3" r="1.2" fill="currentColor"/></svg>',
    usb: '<svg viewBox="0 0 24 24" width="12" height="12"><path d="M12 21V5m0 0l-2.5 2.5M12 5l2.5 2.5M12 15l-5-3.5M7 11.5V9M12 17l5-3.5M17 13.5V11" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    noconn: '<svg viewBox="0 0 24 24" width="26" height="26"><rect x="7" y="2.5" width="10" height="19" rx="3" fill="none" stroke="currentColor" stroke-width="1.6"/><path d="M9 9l6 6m0-6l-6 6" stroke="currentColor" stroke-width="1.6" stroke-linecap="round"/></svg>',
  };

  function getDevice(serial) {
    return S.devices.find((d) => d.serial === serial) || null;
  }

  function stateInfo(state) {
    switch (state) {
      case 'device': return { label: 'Online', cls: 'green', online: true };
      case 'unauthorized': return { label: 'Unauthorized', cls: 'amber' };
      case 'authorizing': return { label: 'Authorizing', cls: 'amber' };
      case 'connecting': return { label: 'Connecting', cls: 'amber' };
      case 'offline': return { label: 'Offline', cls: 'grey' };
      case 'no permissions': return { label: 'No permissions', cls: 'red' };
      case 'recovery': return { label: 'Recovery', cls: 'amber' };
      case 'sideload': return { label: 'Sideload', cls: 'amber' };
      case 'bootloader': return { label: 'Bootloader', cls: 'amber' };
      default: return { label: state || 'Unknown', cls: 'grey' };
    }
  }

  // ---------------------------------------------------------------- events socket
  function connectEvents() {
    const ws = new WebSocket(wsUrl('/ws'));
    S.eventsWs = ws;
    ws.onmessage = (ev) => {
      let msg;
      try { msg = JSON.parse(ev.data); } catch { return; }
      switch (msg.type) {
        case 'snapshot':
          S.devices = msg.devices || [];
          S.adb = msg.adb || S.adb;
          if (Array.isArray(msg.saved)) S.saved = msg.saved;
          onDevicesChanged();
          renderAdbStatus();
          renderSaved();
          break;
        case 'devices':
          S.devices = msg.devices || [];
          onDevicesChanged();
          if (S.modal === 'connect') updateWifiList();
          renderSaved();
          break;
        case 'saved':
          S.saved = msg.saved || [];
          renderSaved();
          break;
        case 'adb':
          S.adb = msg.adb || S.adb;
          renderAdbStatus();
          renderEmpty();
          break;
        case 'job':
          onJob(msg);
          break;
      }
    };
    ws.onclose = () => setTimeout(connectEvents, 1200);
    ws.onerror = () => { try { ws.close(); } catch {} };
  }

  // ---------------------------------------------------------------- devices
  function onDevicesChanged() {
    renderDeviceList();
    const dev = getDevice(S.selected);
    if (S.selected && !dev) {
      selectDevice(null);
    } else if (!S.selected) {
      const first = S.devices.find((d) => d.state === 'device') || S.devices[0];
      if (first) selectDevice(first.serial);
      else { renderDeviceView(); renderEmpty(); }
    } else {
      const wasOnline = S.packages.items.length > 0 || S.overview;
      renderDeviceView();
      if (dev && dev.state === 'device' && !wasOnline) refreshDeviceData();
    }
    if (!S.selected) renderEmpty();
    renderSaved();
  }

  function renderDeviceList() {
    const list = $('#device-list');
    if (!S.devices.length) {
      list.innerHTML = '<div class="device-empty">' + (S.adb.ready ? 'No devices detected' : 'Waiting for ADB…') + '</div>';
      return;
    }
    list.innerHTML = S.devices.map((d) => {
      const si = stateInfo(d.state);
      const name = d.model ? d.model.replace(/_/g, ' ') : (d.state === 'unauthorized' ? 'New device' : 'Android device');
      const net = d.connection === 'network';
      const connPill = net
        ? `<span class="pill wifi">${ICONS.wifi} Wi-Fi</span>`
        : d.connection === 'emulator'
          ? '<span class="pill grey">Emulator</span>'
          : `<span class="pill grey">${ICONS.usb} USB</span>`;
      return `
        <button class="device-item ${d.serial === S.selected ? 'active' : ''}" data-serial="${esc(d.serial)}">
          <div class="d-top"><span class="dot ${si.online ? 'ok' : si.cls === 'amber' ? 'warn' : si.cls === 'red' ? 'bad' : ''}"></span><span class="d-name">${esc(name)}</span></div>
          <div class="d-serial">${esc(d.serial)}</div>
          <div class="d-meta"><span class="pill ${si.cls}">${esc(si.label)}</span>${connPill}</div>
        </button>`;
    }).join('');
  }

  function selectDevice(serial) {
    if (S.selected === serial) return;
    S.selected = serial;
    S.overview = null;
    S.stats = null;
    S.statsLoading = false;
    S.files = { path: '/sdcard', entries: [], loading: false, error: null };
    closeLogcat();
    S.packages = { kind: S.packages.kind, items: [], loading: false, error: null, confirm: null, busy: null };
    S.apk = null;
    S.job = null;
    S.uploading = false;
    closePopover();
    disposeTerminal();
    closeShell();
    renderDeviceList();
    renderDeviceView();
    renderEmpty();
    if (serial) {
      refreshDeviceData();
      if (S.tab === 'shell') {
        requestAnimationFrame(() => {
          ensureTerminal();
          fitTerminal();
          connectShell();
        });
      } else if (S.tab === 'logs') {
        startLogcat();
      } else if (S.tab === 'files') {
        loadFiles(S.files.path);
      }
    }
  }

  function refreshDeviceData() {
    const dev = getDevice(S.selected);
    if (!dev || dev.state !== 'device') return;
    loadOverview();
    loadPackages();
    loadStats();
  }

  async function loadOverview() {
    const serial = S.selected;
    if (!serial) return;
    const r = await api(`/api/devices/${encodeURIComponent(serial)}/overview`);
    if (S.selected !== serial) return;
    if (r.ok) {
      S.overview = r;
      renderDeviceHeader();
    }
  }

  function renderDeviceView() {
    const dev = getDevice(S.selected);
    const view = $('#device-view');
    if (!dev) {
      view.classList.add('hidden');
      $('#empty-state').classList.remove('hidden');
      return;
    }
    view.classList.remove('hidden');
    $('#empty-state').classList.add('hidden');
    renderDeviceHeader();
    setTabUI();
    renderInstall();
    renderPackages();
    renderOverview();
    renderFiles();
    renderLogToolbar();
    renderShellMeta();
  }

  function renderDeviceHeader() {
    const dev = getDevice(S.selected);
    const header = $('#device-header');
    if (!dev) return;
    const si = stateInfo(dev.state);
    const ov = S.overview || {};
    const name = ov.model || (dev.model ? dev.model.replace(/_/g, ' ') : dev.serial);
    const net = dev.connection === 'network';
    const facts = [];
    if (ov.android) facts.push(`<div class="fact"><span>Android</span><strong>${esc(ov.android)}</strong></div>`);
    if (ov.sdk) facts.push(`<div class="fact"><span>SDK</span><strong>${esc(ov.sdk)}</strong></div>`);
    if (ov.manufacturer) facts.push(`<div class="fact"><span>Maker</span><strong>${esc(ov.manufacturer)}</strong></div>`);
    const hint = dev.state === 'unauthorized'
      ? '<span class="pill amber">Accept the USB debugging prompt on the phone</span>'
      : '';
    header.innerHTML = `
      <div class="device-avatar">${ICONS.phone}</div>
      <div class="device-title">
        <h2 dir="auto">${esc(name)}</h2>
        <div class="device-sub">
          <span class="serial">${esc(dev.serial)}</span>
          <span class="pill ${si.cls}">${esc(si.label)}</span>
          ${net ? `<span class="pill wifi">${ICONS.wifi} Wi-Fi</span>` : dev.connection === 'emulator' ? '<span class="pill grey">Emulator</span>' : `<span class="pill grey">${ICONS.usb} USB</span>`}
          ${hint}
        </div>
      </div>
      <div class="device-facts">${facts.join('')}</div>`;
  }

  // ---------------------------------------------------------------- tabs
  function setTab(tab) {
    if (S.tab === tab) return;
    S.tab = tab;
    setTabUI();
    if (tab !== 'logs') closeLogcat();
    if (tab === 'shell') {
      requestAnimationFrame(() => {
        ensureTerminal();
        fitTerminal();
        if (!S.shell.ws || S.shell.serial !== S.selected) connectShell();
      });
    } else if (tab === 'logs') {
      startLogcat();
    } else if (tab === 'files') {
      loadFiles(S.files.path || '/sdcard');
    } else if (tab === 'overview') {
      if (!S.stats && !S.statsLoading) loadStats();
    }
  }

  const TAB_PANELS = ['overview', 'apps', 'files', 'logs', 'shell'];

  function setTabUI() {
    $$('#tabs .tab').forEach((b) => b.classList.toggle('active', b.dataset.tab === S.tab));
    for (const name of TAB_PANELS) {
      const el = $('#tab-' + name);
      if (el) el.classList.toggle('hidden', S.tab !== name);
    }
  }

  // ---------------------------------------------------------------- ADB status + empty state
  function renderAdbStatus() {
    const el = $('#adb-status');
    const a = S.adb;
    let dot = '', title = '', sub = '', action = '';
    if (a.downloading) {
      dot = 'busy';
      title = 'Preparing ADB…';
      sub = 'Downloading Android platform-tools';
    } else if (a.ready && a.server) {
      dot = 'ok';
      title = 'ADB ready';
      sub = `${a.version ? 'v' + a.version + ' · ' : ''}server running`;
      action = '<button class="icon-btn" data-adb-restart title="Restart ADB server" aria-label="Restart ADB server"><svg viewBox="0 0 20 20" width="13" height="13"><path d="M16.3 8.2A6.5 6.5 0 1 0 16.5 12" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/><path d="M16.8 4.4v4h-4" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg></button>';
    } else if (a.ready) {
      dot = 'warn';
      title = 'ADB server not running';
      sub = a.error || 'Try restarting the server';
      action = '<button class="btn tiny" data-adb-restart>Start</button>';
    } else {
      dot = 'bad';
      title = 'ADB not found';
      sub = a.error || 'Platform-tools can be downloaded automatically';
      action = '<button class="btn tiny" data-adb-setup>Set up</button>';
    }
    el.className = 'adb-status' + (a.error && !a.server ? ' error' : '');
    el.innerHTML = `<span class="dot ${dot}"></span><div class="st-text"><div class="st-title">${esc(title)}</div><div class="st-sub">${esc(sub)}</div></div>${action}`;
  }

  function renderEmpty() {
    const el = $('#empty-state');
    if (getDevice(S.selected)) {
      el.classList.add('hidden');
      return;
    }
    el.classList.remove('hidden');
    const a = S.adb;
    if (a.downloading) {
      el.innerHTML = `
        <div class="empty-card">
          <div class="big-icon"><div class="spinner"></div></div>
          <h2>Getting ADB ready…</h2>
          <p>Downloading Android platform-tools (adb) from Google.</p>
        </div>`;
      return;
    }
    if (!a.ready) {
      el.innerHTML = `
        <div class="empty-card">
          <div class="big-icon">${ICONS.noconn}</div>
          <h2>ADB isn't set up yet</h2>
          <p>Android Debug Bridge (adb) is needed to talk to devices. ADB Manager can download Google's platform-tools for you.</p>
          ${a.error ? `<p style="color:#ff9c9c;font-size:12px;word-break:break-word">${esc(a.error)}</p>` : ''}
          <div class="actions">
            <button class="btn primary" data-adb-setup>Download platform-tools</button>
            <button class="btn ghost" data-open-connect>Connect over Wi-Fi</button>
          </div>
        </div>`;
      return;
    }
    el.innerHTML = `
      <div class="empty-card">
        <div class="big-icon">${ICONS.noconn}</div>
        <h2>No devices connected</h2>
        <p>Connect a phone or emulator to get started.</p>
        <ul class="hint-list">
          <li>Enable <strong>Developer options → USB debugging</strong> on the device</li>
          <li>Plug it in with a USB cable and accept the RSA prompt</li>
          <li>Or use <strong>Wireless debugging</strong> (Android 11+) or a device already on TCP/IP</li>
        </ul>
        <div class="actions">
          <button class="btn primary" data-open-connect>Connect over Wi-Fi</button>
          <button class="btn ghost" data-refresh-empty>Refresh</button>
        </div>
      </div>`;
  }

  // ---------------------------------------------------------------- packages
  async function loadPackages() {
    const serial = S.selected;
    if (!serial) return;
    const kind = S.packages.kind;
    S.packages.loading = true;
    S.packages.error = null;
    S.packages.confirm = null;
    renderPackages();
    const r = await api(`/api/devices/${encodeURIComponent(serial)}/packages?kind=${kind}`);
    if (S.selected !== serial || S.packages.kind !== kind) return;
    S.packages.loading = false;
    if (r.ok) {
      S.packages.items = r.packages || [];
      S.packages.error = null;
    } else {
      S.packages.items = [];
      S.packages.error = r.error || 'Failed to list packages';
    }
    renderPackages();
  }

  function renderPackages() {
    const dev = getDevice(S.selected);
    const list = $('#packages-list');
    const count = $('#packages-count');
    const state = S.packages;
    if (!dev) {
      list.innerHTML = '';
      count.textContent = '';
      return;
    }
    if (dev.state !== 'device') {
      count.textContent = '';
      list.innerHTML = `<div class="packages-state">Device is ${esc(stateInfo(dev.state).label.toLowerCase())} — packages are unavailable.</div>`;
      return;
    }
    if (state.loading && !state.items.length) {
      count.textContent = '';
      list.innerHTML = '<div class="packages-state"><span class="spinner"></span>Reading installed packages…</div>';
      return;
    }
    if (state.error) {
      count.textContent = '';
      list.innerHTML = `<div class="packages-state error">${esc(state.error)} <button class="btn tiny" data-pkg-reload>Retry</button></div>`;
      return;
    }
    const q = ($('#pkg-search').value || '').trim().toLowerCase();
    const filtered = q ? state.items.filter((p) => p.package.toLowerCase().includes(q)) : state.items;
    count.textContent = q ? `${filtered.length} of ${state.items.length}` : `${state.items.length}`;
    if (!filtered.length) {
      list.innerHTML = `<div class="packages-state">${state.items.length ? 'No packages match the filter.' : 'No packages in this view.'}</div>`;
      return;
    }
    const isSystem = state.kind === 'system';
    list.innerHTML = filtered.map((p) => {
      const pkg = p.package;
      const busy = state.busy === pkg;
      const confirming = state.confirm === pkg;
      let actions;
      if (confirming) {
        const label = isSystem ? 'Remove for user 0' : 'Uninstall';
        actions = `<span class="pkg-confirm-text">${isSystem ? 'Remove for current user?' : 'Uninstall this app?'}</span>
          <button class="btn tiny danger" data-confirm="${esc(pkg)}" ${busy ? 'disabled' : ''}>${busy ? 'Removing…' : label}</button>
          <button class="btn tiny ghost" data-cancel>Cancel</button>`;
      } else {
        actions = `<button class="btn tiny danger" data-uninstall="${esc(pkg)}">${isSystem ? 'Remove for user 0' : 'Uninstall'}</button>
          <button class="icon-btn" data-app-menu="${esc(pkg)}" title="More actions" aria-label="More actions">⋯</button>`;
      }
      return `
        <div class="pkg-row">
          <div class="pkg-main">
            <div class="pkg-name" dir="auto">${esc(pkg)}</div>
            ${p.apk_path ? `<div class="pkg-path">${esc(p.apk_path)}</div>` : ''}
          </div>
          <div class="pkg-actions">${actions}</div>
        </div>`;
    }).join('');
  }

  async function doUninstall(pkg, user0) {
    const serial = S.selected;
    S.packages.busy = pkg;
    renderPackages();
    const r = await api(`/api/devices/${encodeURIComponent(serial)}/uninstall`, {
      method: 'POST',
      body: JSON.stringify({ package: pkg, user0 }),
    });
    if (S.selected !== serial) return;
    S.packages.busy = null;
    S.packages.confirm = null;
    if (r.ok) {
      S.packages.items = S.packages.items.filter((p) => p.package !== pkg);
      toast(`${pkg} uninstalled`, 'ok');
    } else {
      toast(`${pkg}: ${r.message || r.error || 'uninstall failed'}`, 'err');
    }
    renderPackages();
  }

  // ---------------------------------------------------------------- install
  function setApk(file) {
    if (!file) return;
    if (!/\.apk$/i.test(file.name)) {
      toast('Please choose an .apk file', 'err');
      return;
    }
    S.apk = { file, name: file.name, size: file.size };
    S.job = null;
    renderInstall();
  }

  async function startInstall() {
    if (!S.apk || S.uploading) return;
    const dev = getDevice(S.selected);
    if (!dev || dev.state !== 'device') {
      toast('Device is not ready for installs', 'err');
      return;
    }
    const serial = S.selected;
    const options = {
      reinstall: $('#opt-reinstall').checked,
      downgrade: $('#opt-downgrade').checked,
      grant: $('#opt-grant').checked,
    };
    const fd = new FormData();
    fd.append('options', JSON.stringify(options));
    fd.append('file', S.apk.file, S.apk.name);
    S.uploading = true;
    S.job = { id: null, serial, stage: 'upload', sent: 0, total: S.apk.size };
    renderInstall();
    let res = null;
    try {
      const raw = await fetch(`/api/devices/${encodeURIComponent(serial)}/install`, {
        method: 'POST',
        headers: authHeaders(),
        body: fd,
      });
      res = await raw.json().catch(() => null);
      if (!res) res = { ok: false, error: `HTTP ${raw.status}` };
    } catch (e) {
      res = { ok: false, error: String((e && e.message) || e) };
    }
    S.uploading = false;
    if (S.selected !== serial) return;
    if (!res.ok) {
      S.job = { id: null, serial, stage: 'done', ok: false, message: res.error || 'upload failed' };
      renderInstall();
      return;
    }
    S.job = { id: res.job, serial, stage: 'push', sent: 0, total: res.size || S.apk.size };
    renderInstall();
  }

  function onJob(msg) {
    if (msg.serial !== S.selected) {
      if (msg.stage === 'done') {
        toast(msg.ok ? 'APK installed on device' : `Install failed: ${msg.message || 'unknown error'}`, msg.ok ? 'ok' : 'err');
      }
      return;
    }
    if (S.job && S.job.id && msg.id !== S.job.id) return;
    if (!S.job) S.job = { id: msg.id, serial: msg.serial, stage: msg.stage, sent: 0, total: msg.total || 0 };
    S.job.id = msg.id;
    S.job.stage = msg.stage;
    if (typeof msg.sent === 'number') S.job.sent = msg.sent;
    if (typeof msg.total === 'number') S.job.total = msg.total;
    if (msg.stage === 'done') {
      S.job.ok = !!msg.ok;
      S.job.message = msg.message || '';
      if (msg.ok) {
        toast('APK installed successfully', 'ok');
        S.apk = null;
        loadPackages();
      } else {
        toast(`Install failed: ${S.job.message || 'unknown error'}`, 'err');
      }
    }
    renderInstall();
  }

  function renderInstall() {
    const dev = getDevice(S.selected);
    const dropInner = $('#install-drop-inner');
    const btn = $('#install-btn');
    const prog = $('#install-progress');
    const result = $('#install-result');
    if (!dropInner) return;

    if (S.apk) {
      dropInner.innerHTML = `
        <div class="drop-icon">${ICONS.file}</div>
        <div style="min-width:0">
          <div class="drop-title">${esc(S.apk.name)}</div>
          <div class="drop-sub">${fmtBytes(S.apk.size)} · click to choose a different APK</div>
        </div>`;
    } else {
      dropInner.innerHTML = `
        <div class="drop-icon">${ICONS.apk}</div>
        <div style="min-width:0">
          <div class="drop-title">Drop an APK here, or click to browse</div>
          <div class="drop-sub">Installs via the device's package manager</div>
        </div>`;
    }

    const online = dev && dev.state === 'device';
    const job = S.job;
    const running = !!(job && ['upload', 'push', 'install'].includes(job.stage));
    btn.disabled = !S.apk || !online || running || S.uploading;
    btn.textContent = running || S.uploading ? 'Installing…' : 'Install APK';

    if (running) {
      prog.classList.remove('hidden');
      const fill = $('#progress-fill');
      const label = $('#progress-label');
      if (job.stage === 'upload') {
        fill.style.width = '8%';
        label.textContent = 'Uploading APK…';
      } else if (job.stage === 'push') {
        const pct = job.total ? Math.min(100, Math.round((job.sent / job.total) * 100)) : 0;
        fill.style.width = `${pct}%`;
        label.textContent = `Pushing to device · ${pct}% · ${fmtBytes(job.sent)} / ${fmtBytes(job.total)}`;
      } else {
        fill.style.width = '100%';
        label.textContent = 'Installing on device…';
      }
    } else {
      prog.classList.add('hidden');
    }

    if (job && job.stage === 'done') {
      result.classList.remove('hidden', 'ok', 'err');
      result.classList.add(job.ok ? 'ok' : 'err');
      result.textContent = job.ok ? 'Installed successfully.' : `Install failed: ${job.message || 'unknown error'}`;
    } else {
      result.classList.add('hidden');
    }
  }

  // ---------------------------------------------------------------- shell
  function setShellStatus(status) {
    S.shell.status = status;
    renderShellMeta();
  }

  function renderShellMeta() {
    const dot = $('#shell-dot');
    const text = $('#shell-status-text');
    if (!dot) return;
    const map = { idle: ['', 'idle'], connecting: ['busy', 'connecting…'], connected: ['ok', 'connected'], closed: ['bad', 'session ended'] };
    const [cls, label] = map[S.shell.status] || ['', S.shell.status];
    dot.className = `dot ${cls}`;
    text.textContent = label;
    const serialEl = $('#shell-status-serial');
    if (serialEl) serialEl.textContent = S.shell.serial || '';
  }

  function ensureTerminal() {
    if (S.shell.term) return;
    const container = $('#terminal');
    if (!window.Terminal || !window.FitAddon) {
      container.innerHTML = '<div class="packages-state error">Terminal assets failed to load.</div>';
      return;
    }
    const term = new window.Terminal({
      fontSize: 13,
      fontFamily: 'ui-monospace, "SF Mono", Menlo, Consolas, "Liberation Mono", monospace',
      lineHeight: 1.25,
      cursorBlink: true,
      scrollback: 8000,
      macOptionIsMeta: true,
      theme: {
        background: '#0b0f13', foreground: '#dfe5ec', cursor: '#3ddc84', cursorAccent: '#0b0f13',
        selectionBackground: 'rgba(61,220,132,0.25)',
        black: '#11161c', red: '#ff6b6b', green: '#3ddc84', yellow: '#f2b544',
        blue: '#6aa9ff', magenta: '#c792ea', cyan: '#4fd6c8', white: '#d7dde5',
        brightBlack: '#5c6575', brightRed: '#ff8f8f', brightGreen: '#66e6a3', brightYellow: '#ffd27a',
        brightBlue: '#8fc0ff', brightMagenta: '#ddb3f5', brightCyan: '#7ae8dc', brightWhite: '#ffffff',
      },
    });
    const fit = new window.FitAddon.FitAddon();
    term.loadAddon(fit);
    term.open(container);
    S.shell.term = term;
    S.shell.fit = fit;
    term.onData((d) => {
      const ws = S.shell.ws;
      if (ws && ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify({ t: 'in', d }));
    });
    term.onResize(({ rows, cols }) => {
      const ws = S.shell.ws;
      if (ws && ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify({ t: 'resize', rows, cols }));
      S.shell.size = { rows, cols };
    });
  }

  function disposeTerminal() {
    if (S.shell.term) {
      try { S.shell.term.dispose(); } catch {}
      S.shell.term = null;
      S.shell.fit = null;
    }
    const container = $('#terminal');
    if (container) container.innerHTML = '';
  }

  function fitTerminal() {
    if (!S.shell.fit || !S.shell.term) return;
    const container = $('#terminal');
    if (!container || container.offsetWidth === 0) return;
    try { S.shell.fit.fit(); } catch {}
  }

  function closeShell() {
    if (S.shell.ws) {
      const ws = S.shell.ws;
      S.shell.ws = null;
      try { ws.close(); } catch {}
    }
    S.shell.serial = null;
    setShellStatus('idle');
  }

  function connectShell() {
    if (!S.selected || !S.shell.term) return;
    const serial = S.selected;
    const dev = getDevice(serial);
    if (!dev || dev.state !== 'device') {
      S.shell.term.write(`\r\n\x1b[38;5;244mDevice is ${stateInfo(dev ? dev.state : 'disconnected').label.toLowerCase()}.\x1b[0m\r\n`);
      return;
    }
    if (S.shell.ws) {
      const old = S.shell.ws;
      S.shell.ws = null;
      try { old.close(); } catch {}
    }
    fitTerminal();
    const cols = S.shell.term.cols;
    const rows = S.shell.term.rows;
    S.shell.serial = serial;
    setShellStatus('connecting');
    const url = wsUrl(`/ws/shell?serial=${encodeURIComponent(serial)}&pty=1&cols=${cols}&rows=${rows}&term=xterm-256color`);
    const ws = new WebSocket(url);
    ws.binaryType = 'arraybuffer';
    S.shell.ws = ws;
    ws.onmessage = (ev) => {
      if (typeof ev.data === 'string') {
        let m;
        try { m = JSON.parse(ev.data); } catch { return; }
        if (m.t === 'ready') {
          setShellStatus('connected');
          if (S.shell.term) {
            S.shell.term.focus();
            const size = S.shell.size;
            if (size) ws.send(JSON.stringify({ t: 'resize', rows: size.rows, cols: size.cols }));
          }
        } else if (m.t === 'exit') {
          setShellStatus('closed');
          if (S.shell.term) {
            S.shell.term.write(`\r\n\x1b[38;5;244m[session ended${m.code != null ? ` · exit ${m.code}` : ''}]\x1b[0m\r\n`);
          }
        } else if (m.t === 'error') {
          setShellStatus('closed');
          if (S.shell.term) S.shell.term.write(`\r\n\x1b[31m${esc(m.message || 'shell error')}\x1b[0m\r\n`);
        }
      } else if (ev.data instanceof ArrayBuffer && S.shell.term) {
        S.shell.term.write(new Uint8Array(ev.data));
      }
    };
    ws.onclose = () => {
      if (S.shell.ws === ws) {
        S.shell.ws = null;
        if (S.shell.status !== 'closed') setShellStatus('closed');
      }
    };
    ws.onerror = () => {};
  }

  // ---------------------------------------------------------------- overview / stats
  async function loadStats() {
    const serial = S.selected;
    if (!serial) return;
    const dev = getDevice(serial);
    if (!dev || dev.state !== 'device') {
      S.stats = null;
      S.statsLoading = false;
      renderOverview();
      return;
    }
    if (S.statsLoading) return;
    S.statsLoading = true;
    renderOverview();
    const r = await api(`/api/devices/${encodeURIComponent(serial)}/stats`);
    if (S.selected !== serial) return;
    S.statsLoading = false;
    S.stats = r.ok ? r : { error: r.error || 'Could not read device stats' };
    renderOverview();
  }

  function fmtDuration(seconds) {
    if (!Number.isFinite(seconds)) return null;
    const s = Math.floor(seconds);
    const d = Math.floor(s / 86400);
    const h = Math.floor((s % 86400) / 3600);
    const m = Math.floor((s % 3600) / 60);
    if (d > 0) return `${d}d ${h}h`;
    if (h > 0) return `${h}h ${m}m`;
    return `${m}m`;
  }

  const ICON = {
    screenshot: '<svg viewBox="0 0 24 24" width="18" height="18"><rect x="3" y="6.5" width="18" height="13" rx="3" fill="none" stroke="currentColor" stroke-width="1.7"/><circle cx="12" cy="13" r="3.2" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M8.5 6.5l1.3-2h4.4l1.3 2" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/></svg>',
    sun: '<svg viewBox="0 0 24 24" width="18" height="18"><circle cx="12" cy="12" r="4" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M12 2.5v2.2M12 19.3v2.2M2.5 12h2.2M19.3 12h2.2M5.3 5.3l1.5 1.5M17.2 17.2l1.5 1.5M18.7 5.3l-1.5 1.5M6.8 17.2l-1.5 1.5" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/></svg>',
    moon: '<svg viewBox="0 0 24 24" width="18" height="18"><path d="M20 14.5A8.2 8.2 0 0 1 9.5 4a8.2 8.2 0 1 0 10.5 10.5z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/></svg>',
    wifi: '<svg viewBox="0 0 24 24" width="18" height="18"><path d="M3 9.5a13 13 0 0 1 18 0M6.5 13a8 8 0 0 1 11 0M10 16.4a3.2 3.2 0 0 1 4 0" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><circle cx="12" cy="19.3" r="1.2" fill="currentColor"/></svg>',
    restart: '<svg viewBox="0 0 24 24" width="18" height="18"><path d="M19.5 12a7.5 7.5 0 1 1-2.2-5.3" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/><path d="M19.7 4.5v4.2h-4.2" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    recovery: '<svg viewBox="0 0 24 24" width="18" height="18"><path d="M12 3l7.5 3v5.5c0 4.6-3.1 8.2-7.5 9.5-4.4-1.3-7.5-4.9-7.5-9.5V6L12 3z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/><path d="M9.3 12l2 2 3.5-3.8" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>',
    bootloader: '<svg viewBox="0 0 24 24" width="18" height="18"><rect x="6.5" y="6.5" width="11" height="11" rx="2" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M9.5 3v3.5M14.5 3v3.5M9.5 17.5V21M14.5 17.5V21M3 9.5h3.5M3 14.5h3.5M17.5 9.5H21M17.5 14.5H21" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/></svg>',
    power: '<svg viewBox="0 0 24 24" width="18" height="18"><path d="M12 3.5v8" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/><path d="M6.8 6.8a8 8 0 1 0 10.4 0" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/></svg>',
    battery: '<svg viewBox="0 0 24 24" width="17" height="17"><rect x="2.5" y="7.5" width="16" height="9" rx="2.5" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M21 10.5v3" stroke="currentColor" stroke-width="1.9" stroke-linecap="round"/></svg>',
    storage: '<svg viewBox="0 0 24 24" width="17" height="17"><ellipse cx="12" cy="6" rx="7.5" ry="3" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M4.5 6v6c0 1.7 3.4 3 7.5 3s7.5-1.3 7.5-3V6M4.5 12v6c0 1.7 3.4 3 7.5 3s7.5-1.3 7.5-3v-6" fill="none" stroke="currentColor" stroke-width="1.7"/></svg>',
    memory: '<svg viewBox="0 0 24 24" width="17" height="17"><rect x="5" y="7" width="14" height="10" rx="2" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M9 7V4.5M12 7V4.5M15 7V4.5M9 19.5V17M12 19.5V17M15 19.5V17" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/></svg>',
    network: '<svg viewBox="0 0 24 24" width="17" height="17"><circle cx="12" cy="12" r="9" fill="none" stroke="currentColor" stroke-width="1.7"/><path d="M3.5 12h17M12 3c2.6 2.4 4 5.5 4 9s-1.4 6.6-4 9c-2.6-2.4-4-5.5-4-9s1.4-6.6 4-9z" fill="none" stroke="currentColor" stroke-width="1.6"/></svg>',
    folder: '<svg viewBox="0 0 24 24" width="20" height="20"><path d="M3.5 7a2 2 0 0 1 2-2h4l2 2.2h7a2 2 0 0 1 2 2V17a2 2 0 0 1-2 2h-13a2 2 0 0 1-2-2V7z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/></svg>',
    file: '<svg viewBox="0 0 24 24" width="19" height="19"><path d="M6.5 3h7l4.5 4.5V20a1.2 1.2 0 0 1-1.2 1.2H6.5A1.2 1.2 0 0 1 5.3 20V4.2A1.2 1.2 0 0 1 6.5 3z" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/><path d="M13.5 3v4.5H18" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linejoin="round"/></svg>',
    download: '<svg viewBox="0 0 24 24" width="16" height="16"><path d="M12 4v11m0 0l-4-4m4 4l4-4" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"/><path d="M4.5 19h15" stroke="currentColor" stroke-width="1.8" stroke-linecap="round"/></svg>',
    trash: '<svg viewBox="0 0 24 24" width="16" height="16"><path d="M4.5 7h15M9.5 7V4.8h5V7M6.5 7l.8 12.2a1.2 1.2 0 0 0 1.2 1.1h7a1.2 1.2 0 0 0 1.2-1.1L17.5 7" fill="none" stroke="currentColor" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>',
  };

  function statCard({ label, icon, value, unit, sub, meter, meterClass, iconClass }) {
    return `<div class="stat-card card">
      <div class="stat-top"><span class="stat-label">${esc(label)}</span><span class="stat-icon ${iconClass || ''}">${icon}</span></div>
      <div class="stat-value">${value}${unit ? `<small>${esc(unit)}</small>` : ''}</div>
      <div class="stat-sub">${esc(sub || '')}</div>
      ${meter != null ? `<div class="meter ${meterClass || ''}"><i style="width:${Math.max(0, Math.min(100, meter)).toFixed(1)}%"></i></div>` : ''}
    </div>`;
  }

  function renderOverview() {
    const grid = $('#stats-grid');
    if (!grid) return;
    const dev = getDevice(S.selected);
    const st = S.stats;
    const online = dev && dev.state === 'device';
    if (!online) {
      grid.innerHTML = statCard({ label: 'Battery', icon: ICON.battery, value: '—', sub: 'Device offline' })
        + statCard({ label: 'Storage', icon: ICON.storage, value: '—', sub: '' })
        + statCard({ label: 'Memory', icon: ICON.memory, value: '—', sub: '' })
        + statCard({ label: 'Network', icon: ICON.network, value: '—', sub: '' });
      $('#device-info-card').innerHTML = '';
      $('#quick-actions').innerHTML = '';
      return;
    }
    if (st && st.error) {
      grid.innerHTML = `<div class="packages-state error" style="grid-column:1/-1">${esc(st.error)} <button class="btn tiny" data-stats-reload>Retry</button></div>`;
    } else if (!st) {
      grid.innerHTML = statCard({ label: 'Battery', icon: ICON.battery, value: '…', sub: 'Reading device' })
        + statCard({ label: 'Storage', icon: ICON.storage, value: '…', sub: '' })
        + statCard({ label: 'Memory', icon: ICON.memory, value: '…', sub: '' })
        + statCard({ label: 'Network', icon: ICON.network, value: '…', sub: '' });
    } else {
      const bat = st.battery || {};
      const bLevel = Number.isFinite(bat.level) ? bat.level : null;
      const bSub = [bat.charging ? 'Charging' : 'On battery'];
      if (Number.isFinite(bat.temperature)) bSub.push(`${bat.temperature.toFixed(1)} °C`);
      const batCard = statCard({
        label: 'Battery', icon: ICON.battery,
        value: bLevel != null ? `${bLevel}` : '—', unit: bLevel != null ? '%' : '',
        sub: bLevel != null ? bSub.join(' · ') : 'No battery info',
        meter: bLevel, meterClass: bLevel != null && bLevel <= 15 ? 'hot' : '',
        iconClass: bat.charging ? 'good' : (bLevel != null && bLevel <= 15 ? 'warn' : ''),
      });
      const storage = st.storage;
      const stoCard = storage && storage.total ? (() => {
        const pct = storage.total ? (storage.used / storage.total) * 100 : 0;
        return statCard({
          label: 'Storage', icon: ICON.storage,
          value: fmtBytes(storage.used), unit: `of ${fmtBytes(storage.total)}`,
          sub: `${pct.toFixed(0)}% used · ${fmtBytes(storage.free)} free`,
          meter: pct, meterClass: pct > 90 ? 'hot' : pct > 75 ? 'warn' : '',
        });
      })() : statCard({ label: 'Storage', icon: ICON.storage, value: '—', sub: 'Unavailable' });
      const mem = st.memory;
      const memCard = mem && mem.total ? (() => {
        const avail = Number.isFinite(mem.available) ? mem.available : 0;
        const used = Math.max(0, mem.total - avail);
        const pct = mem.total ? (used / mem.total) * 100 : 0;
        return statCard({
          label: 'Memory', icon: ICON.memory,
          value: fmtBytes(used), unit: `of ${fmtBytes(mem.total)}`,
          sub: `${pct.toFixed(0)}% in use`,
          meter: pct, meterClass: pct > 90 ? 'warn' : '',
        });
      })() : statCard({ label: 'Memory', icon: ICON.memory, value: '—', sub: 'Unavailable' });
      const netCard = st.ip
        ? statCard({ label: 'Network', icon: ICON.network, value: esc(st.ip), unit: '', sub: dev.connection === 'network' ? 'Wi‑Fi · ADB 5555' : 'Wi‑Fi network', iconClass: 'good' })
        : statCard({ label: 'Network', icon: ICON.network, value: dev.connection === 'usb' ? 'USB' : '—', sub: dev.connection === 'usb' ? 'Connected over cable' : 'No Wi‑Fi address' });
      grid.innerHTML = batCard + stoCard + memCard + netCard;
    }

    // Device info
    const ov = S.overview || {};
    const row = (k, v) => (v ? `<div class="kv"><span class="k">${esc(k)}</span><span class="v" dir="auto">${esc(v)}</span></div>` : '');
    const uptime = st && Number.isFinite(st.uptime) ? fmtDuration(st.uptime) : null;
    $('#device-info-card').innerHTML = `<h2>Device</h2><div class="kv-list">
      ${row('Model', ov.model || (dev.model ? dev.model.replace(/_/g, ' ') : null))}
      ${row('Manufacturer', ov.manufacturer)}
      ${row('Codename', ov.codename)}
      ${row('Android', ov.android ? `${ov.android} (SDK ${ov.sdk || '?'})` : null)}
      ${row('Build', ov.build)}
      ${row('Security patch', ov.security_patch)}
      ${row('Serial', dev.serial)}
      ${row('Connection', dev.connection === 'network' ? 'Wi‑Fi' : dev.connection === 'usb' ? 'USB' : dev.connection)}
      ${row('Uptime', uptime)}
    </div>`;

    // Quick actions
    const actions = [
      { id: 'screenshot', label: 'Screenshot', icon: ICON.screenshot, accent: true },
      { id: 'tcpip', label: 'Wireless ADB', icon: ICON.wifi },
      { id: 'wake', label: 'Wake', icon: ICON.sun },
      { id: 'sleep', label: 'Sleep', icon: ICON.moon },
      { id: 'reboot', label: 'Restart', icon: ICON.restart, confirm: 'Restart the device?' },
      { id: 'recovery', label: 'Recovery', icon: ICON.recovery, confirm: 'Reboot into recovery mode?' },
      { id: 'bootloader', label: 'Bootloader', icon: ICON.bootloader, confirm: 'Reboot into the bootloader?' },
      { id: 'poweroff', label: 'Power off', icon: ICON.power, danger: true, confirm: 'Power the device off?' },
    ];
    $('#quick-actions').innerHTML = actions.map((a) => `
      <button class="action-btn ${a.accent ? 'accent' : ''} ${a.danger ? 'danger' : ''}" data-action="${a.id}" ${a.confirm ? `data-confirm="${esc(a.confirm)}"` : ''}>
        <span class="a-icon">${a.icon}</span><span>${esc(a.label)}</span>
      </button>`).join('');
  }

  async function doControl(action) {
    const serial = S.selected;
    if (!serial) return;
    const r = await api(`/api/devices/${encodeURIComponent(serial)}/control`, { method: 'POST', body: JSON.stringify({ action }) });
    if (r.ok) {
      toast(r.message || 'Done', 'ok');
      if (action === 'tcpip') loadStats();
    } else {
      toast(r.error || 'Action failed', 'err');
    }
  }

  // ---------------------------------------------------------------- dialogs
  function openDialog({ title, content, wide = false, onClose = null }) {
    closeDialog();
    const root = $('#dialog-root');
    root.innerHTML = `<div class="modal-backdrop" data-dialog-backdrop>
      <div class="modal ${wide ? 'wide' : ''}" role="dialog" aria-modal="true">
        <div class="modal-head"><h3>${esc(title)}</h3><button class="icon-btn" data-dialog-close aria-label="Close">✕</button></div>
        <div class="modal-body">${content}</div>
      </div></div>`;
    const body = root.querySelector('.modal-body');
    S.dialogOnClose = onClose;
    root.querySelector('[data-dialog-close]').addEventListener('click', closeDialog);
    root.querySelector('[data-dialog-backdrop]').addEventListener('click', (e) => {
      if (e.target.matches('[data-dialog-backdrop]')) closeDialog();
    });
    return { body };
  }

  function closeDialog() {
    const root = $('#dialog-root');
    if (root) root.innerHTML = '';
    const cb = S.dialogOnClose;
    S.dialogOnClose = null;
    if (cb) cb();
  }

  function confirmDialog({ title, message, confirmLabel = 'Confirm', danger = false, onConfirm }) {
    const { body } = openDialog({
      title,
      content: `<div class="modal-note">${esc(message)}</div>
        <div class="modal-actions"><button class="btn ghost" data-cancel>Cancel</button>
        <button class="btn ${danger ? 'danger' : 'primary'}" data-ok>${esc(confirmLabel)}</button></div>`,
    });
    body.querySelector('[data-cancel]').addEventListener('click', closeDialog);
    body.querySelector('[data-ok]').addEventListener('click', async () => {
      closeDialog();
      await onConfirm();
    });
  }

  function promptDialog({ title, label, placeholder, confirmLabel, onOk }) {
    const { body } = openDialog({
      title,
      content: `<div class="field"><label>${esc(label)}</label><input id="dialog-input" placeholder="${esc(placeholder || '')}" autocomplete="off" spellcheck="false"></div>
        <div class="modal-actions"><button class="btn ghost" data-cancel>Cancel</button>
        <button class="btn primary" data-ok>${esc(confirmLabel)}</button></div>`,
    });
    const input = body.querySelector('#dialog-input');
    const submit = async () => {
      const value = input.value.trim();
      if (!value) { input.focus(); return; }
      closeDialog();
      await onOk(value);
    };
    body.querySelector('[data-cancel]').addEventListener('click', closeDialog);
    body.querySelector('[data-ok]').addEventListener('click', submit);
    input.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); submit(); } });
    input.focus();
  }

  // ---------------------------------------------------------------- screenshot
  async function openScreenshot() {
    const serial = S.selected;
    if (!serial) return;
    const dev = getDevice(serial);
    if (!dev || dev.state !== 'device') { toast('Device is not online', 'err'); return; }
    let objectUrl = null;
    const { body } = openDialog({
      title: 'Screenshot',
      wide: true,
      content: `<div class="shot-wrap"><div class="shot-loading"><span class="spinner"></span>Capturing screen…</div></div>
        <div class="modal-actions shot-footer"></div>`,
      onClose: () => { if (objectUrl) URL.revokeObjectURL(objectUrl); },
    });
    try {
      const res = await fetch(`/api/devices/${encodeURIComponent(serial)}/screenshot`, { headers: authHeaders() });
      const wrap = body.querySelector('.shot-wrap');
      if (!wrap) return;
      if (!res.ok) {
        let msg = `HTTP ${res.status}`;
        try { const j = await res.json(); msg = j.error || msg; } catch {}
        wrap.innerHTML = `<div class="shot-loading">${esc(msg)}</div>`;
        return;
      }
      const blob = await res.blob();
      objectUrl = URL.createObjectURL(blob);
      wrap.innerHTML = `<img alt="Device screenshot" src="${objectUrl}">`;
      const footer = body.querySelector('.shot-footer');
      if (footer) {
        footer.innerHTML = `<button class="btn ghost small" data-shot-again>Capture again</button>
          <button class="btn primary small" data-shot-save>Save to Downloads</button>`;
        footer.querySelector('[data-shot-save]').addEventListener('click', async (e) => {
          e.currentTarget.disabled = true;
          const r = await api(`/api/devices/${encodeURIComponent(serial)}/screenshot/save`, { method: 'POST' });
          e.currentTarget.disabled = false;
          if (r.ok) toast(`Saved to ${r.path}`, 'ok');
          else toast(r.error || 'Could not save screenshot', 'err');
        });
        footer.querySelector('[data-shot-again]').addEventListener('click', () => {
          closeDialog();
          openScreenshot();
        });
      }
    } catch (e) {
      const wrap = body.querySelector('.shot-wrap');
      if (wrap) wrap.innerHTML = `<div class="shot-loading">${esc(String((e && e.message) || e))}</div>`;
    }
  }

  // ---------------------------------------------------------------- app extras
  async function appAction(pkg, kind) {
    const serial = S.selected;
    if (!serial) return;
    if (kind === 'stop') {
      const r = await api(`/api/devices/${encodeURIComponent(serial)}/app/stop`, { method: 'POST', body: JSON.stringify({ package: pkg }) });
      toast(r.ok ? `${pkg} stopped` : (r.error || 'Could not stop app'), r.ok ? 'ok' : 'err');
    } else if (kind === 'clear') {
      confirmDialog({
        title: `Clear data for ${pkg}?`,
        message: 'This erases the app’s settings and files on the device.',
        confirmLabel: 'Clear data',
        danger: true,
        onConfirm: async () => {
          const r = await api(`/api/devices/${encodeURIComponent(serial)}/app/clear`, { method: 'POST', body: JSON.stringify({ package: pkg }) });
          if (r.ok) toast(`${pkg}: data cleared`, 'ok');
          else toast(r.message || r.error || 'Could not clear data', 'err');
        },
      });
    } else if (kind === 'info') {
      const { body } = openDialog({ title: 'App info', content: `<div class="shot-loading"><span class="spinner"></span>Loading…</div>` });
      const r = await api(`/api/devices/${encodeURIComponent(serial)}/app/info?package=${encodeURIComponent(pkg)}`);
      if (!r.ok) {
        body.innerHTML = `<div class="modal-note" style="color:#ff9c9c">${esc(r.error || 'Could not read app info')}</div>`;
        return;
      }
      const row = (k, v) => (v ? `<div class="kv"><span class="k">${esc(k)}</span><span class="v" dir="auto">${esc(v)}</span></div>` : '');
      body.innerHTML = `<div class="kv-list">
        ${row('Package', r.package)}
        ${row('Version', r.version_name ? `${r.version_name} (${r.version_code || '?'})` : r.version_code)}
        ${row('Target SDK', r.target_sdk)}
        ${row('Min SDK', r.min_sdk)}
        ${row('Installed', r.first_install)}
        ${row('Updated', r.last_update)}
        ${row('Data folder', r.data_dir)}
        ${row('APK path', r.code_path)}
      </div>`;
    }
  }

  function openPopover(anchor, pkg) {
    closePopover();
    const el = document.createElement('div');
    el.className = 'popover';
    el.innerHTML = `
      <button data-pop="info">App info</button>
      <button data-pop="stop">Force stop</button>
      <button data-pop="clear">Clear data</button>
      <div class="pop-sep"></div>
      <button data-pop="uninstall" class="danger">Uninstall</button>`;
    document.body.appendChild(el);
    const rect = anchor.getBoundingClientRect();
    const w = el.offsetWidth;
    const h = el.offsetHeight;
    const left = Math.min(rect.right - w, window.innerWidth - w - 10);
    let top = rect.bottom + 6;
    if (top + h > window.innerHeight - 10) top = Math.max(10, rect.top - h - 6);
    el.style.left = `${Math.max(10, left)}px`;
    el.style.top = `${top}px`;
    el.addEventListener('click', (e) => {
      const btn = e.target.closest('[data-pop]');
      if (!btn) return;
      const kind = btn.dataset.pop;
      closePopover();
      if (kind === 'uninstall') {
        S.packages.confirm = pkg;
        renderPackages();
      } else {
        appAction(pkg, kind);
      }
    });
    S.appMenu = { el, pkg };
  }

  function closePopover() {
    if (S.appMenu && S.appMenu.el) S.appMenu.el.remove();
    S.appMenu = null;
  }

  // ---------------------------------------------------------------- files
  function normalizePath(p) {
    let path = (p || '').trim();
    if (!path.startsWith('/')) path = '/' + path;
    path = path.replace(/\/+/g, '/');
    if (path.length > 1) path = path.replace(/\/$/, '');
    return path;
  }

  function joinPath(dir, name) {
    return (dir === '/' ? '' : dir.replace(/\/$/, '')) + '/' + name;
  }

  async function loadFiles(path) {
    const serial = S.selected;
    if (!serial) return;
    const target = normalizePath(path);
    const dev = getDevice(serial);
    if (!dev || dev.state !== 'device') {
      S.files = { path: target, entries: [], loading: false, error: 'Device is not online' };
      renderFiles();
      return;
    }
    S.files = { path: target, entries: [], loading: true, error: null };
    renderFiles();
    const r = await api(`/api/devices/${encodeURIComponent(serial)}/files?path=${encodeURIComponent(target)}`);
    if (S.selected !== serial) return;
    if (r.ok) S.files = { path: normalizePath(r.path || target), entries: r.entries || [], loading: false, error: null };
    else S.files = { path: target, entries: [], loading: false, error: r.error || 'Cannot read this folder' };
    renderFiles();
  }

  function renderFiles() {
    const pathInput = $('#files-path');
    const list = $('#files-list');
    if (!pathInput || !list) return;
    if (document.activeElement !== pathInput) pathInput.value = S.files.path;
    const dev = getDevice(S.selected);
    if (!dev) { list.innerHTML = ''; return; }
    if (S.files.loading) {
      list.innerHTML = '<div class="files-state"><span class="spinner"></span>Reading folder…</div>';
      return;
    }
    if (S.files.error) {
      list.innerHTML = `<div class="files-state error">${esc(S.files.error)} <button class="btn tiny" data-files-retry>Retry</button></div>`;
      return;
    }
    if (!S.files.entries.length) {
      list.innerHTML = '<div class="files-state">This folder is empty. Drop files here to upload.</div>';
      return;
    }
    list.innerHTML = S.files.entries.map((f) => `
      <div class="file-row ${f.dir ? 'dir' : ''}" data-file="${esc(f.name)}" data-dir="${f.dir ? '1' : '0'}">
        <span class="f-icon ${f.dir ? 'folder' : ''}">${f.dir ? ICON.folder : ICON.file}</span>
        <span class="f-name" dir="auto" title="${esc(f.name)}">${esc(f.name)}</span>
        <span class="f-size">${f.dir ? '' : (Number.isFinite(f.size) ? fmtBytes(f.size) : '')}</span>
        <span class="f-actions">
          ${f.dir ? '' : `<button class="icon-btn" data-file-download="${esc(f.name)}" title="Download" aria-label="Download">${ICON.download}</button>`}
          <button class="icon-btn" data-file-delete="${esc(f.name)}" title="Delete" aria-label="Delete">${ICON.trash}</button>
        </span>
      </div>`).join('');
  }

  async function downloadFile(name) {
    const serial = S.selected;
    const remote = joinPath(S.files.path, name);
    toast(`Downloading ${name}…`, '');
    try {
      const res = await fetch(`/api/devices/${encodeURIComponent(serial)}/files/download?path=${encodeURIComponent(remote)}`, { headers: authHeaders() });
      if (!res.ok) {
        let msg = `HTTP ${res.status}`;
        try { const j = await res.json(); msg = j.error || msg; } catch {}
        toast(msg, 'err');
        return;
      }
      const blob = await res.blob();
      const url = URL.createObjectURL(blob);
      const a = document.createElement('a');
      a.href = url;
      a.download = name;
      document.body.appendChild(a);
      a.click();
      a.remove();
      setTimeout(() => URL.revokeObjectURL(url), 30000);
      toast(`Downloaded ${name}`, 'ok');
    } catch (e) {
      toast(String((e && e.message) || e), 'err');
    }
  }

  async function uploadFiles(fileList) {
    const serial = S.selected;
    const files = [...fileList];
    if (!serial || !files.length) return;
    for (const file of files) {
      const fd = new FormData();
      fd.append('path', S.files.path);
      fd.append('file', file, file.name);
      const r = await api(`/api/devices/${encodeURIComponent(serial)}/files/upload`, { method: 'POST', body: fd });
      if (r.ok) toast(`Uploaded ${file.name}`, 'ok');
      else toast(`${file.name}: ${r.error || 'upload failed'}`, 'err');
    }
    loadFiles(S.files.path);
  }

  // ---------------------------------------------------------------- logcat
  function parseLogLine(raw) {
    let m = raw.match(/^(\d\d-\d\d\s+\d\d:\d\d:\d\d\.\d+)\s+(\d+)\s+(\d+)\s+([VDIWEFA])\s+(.*)$/);
    if (m) return { ts: m[1], level: m[4], text: m[5] };
    m = raw.match(/^(\d\d-\d\d\s+\d\d:\d\d:\d\d\.\d+)\s+([VDIWEFA])\/(.*)$/);
    if (m) return { ts: m[1], level: m[2], text: m[3] };
    return { ts: '', level: '', text: raw };
  }

  const LEVEL_RANK = { V: 0, D: 1, I: 2, W: 3, E: 4, F: 4, A: 4 };

  function logMatches(line) {
    const lv = S.logs.level;
    if (lv !== 'all') {
      const r = LEVEL_RANK[line.level];
      if (r == null || r < LEVEL_RANK[lv.toUpperCase()]) return false;
    }
    if (S.logs.search && !line.text.toLowerCase().includes(S.logs.search)) return false;
    return true;
  }

  function logLineEl(line) {
    const div = document.createElement('div');
    div.className = 'log-line' + (line.level ? ' ' + line.level : '');
    div.innerHTML = (line.ts ? `<span class="ts">${esc(line.ts)}</span> ` : '')
      + (line.level ? `<span class="lvl">${esc(line.level)}</span> ` : '')
      + esc(line.text);
    return div;
  }

  function renderLogToolbar() {
    const status = $('#log-status');
    if (!status) return;
    const map = { idle: ['', 'idle'], connecting: ['busy', 'connecting…'], streaming: ['ok', 'streaming'], ended: ['', 'stopped'], error: ['bad', 'error'], offline: ['warn', 'device offline'] };
    const [cls, label] = map[S.logs.status] || ['', S.logs.status];
    status.innerHTML = `<span class="dot ${cls}"></span>${esc(label)}`;
    const pause = $('#log-pause');
    if (pause) pause.textContent = S.logs.paused ? 'Resume' : 'Pause';
    $$('#log-level .seg').forEach((b) => b.classList.toggle('active', b.dataset.level === S.logs.level));
  }

  function renderLogView() {
    const view = $('#log-view');
    if (!view) return;
    const frag = document.createDocumentFragment();
    let shown = 0;
    for (const line of S.logs.lines) {
      if (!logMatches(line)) continue;
      frag.appendChild(logLineEl(line));
      shown++;
    }
    view.innerHTML = '';
    if (!shown) {
      view.innerHTML = '<div class="files-state">No log lines yet. Turn on logging or interact with the device.</div>';
    } else {
      view.appendChild(frag);
      view.scrollTop = view.scrollHeight;
    }
  }

  function appendLogLines(lines) {
    const view = $('#log-view');
    if (!view) return;
    const filtered = lines.filter(logMatches);
    if (!filtered.length) return;
    const atBottom = view.scrollHeight - view.scrollTop - view.clientHeight < 48;
    if (view.querySelector('.files-state')) view.innerHTML = '';
    const frag = document.createDocumentFragment();
    for (const line of filtered) frag.appendChild(logLineEl(line));
    view.appendChild(frag);
    while (view.children.length > 3000) view.removeChild(view.firstChild);
    if (atBottom) view.scrollTop = view.scrollHeight;
  }

  function setLogStatus(status) {
    S.logs.status = status;
    renderLogToolbar();
  }

  function closeLogcat() {
    if (S.logs.ws) {
      const ws = S.logs.ws;
      S.logs.ws = null;
      try { ws.close(); } catch {}
    }
    S.logs.serial = null;
    S.logs.status = 'idle';
    S.logs.lines = [];
    S.logs.pending = '';
    renderLogToolbar();
  }

  function startLogcat() {
    if (!S.selected) return;
    const dev = getDevice(S.selected);
    if (!dev || dev.state !== 'device') { setLogStatus('offline'); return; }
    if (S.logs.ws && S.logs.serial === S.selected) return;
    closeLogcat();
    const serial = S.selected;
    S.logs.serial = serial;
    setLogStatus('connecting');
    const ws = new WebSocket(wsUrl(`/ws/logcat?serial=${encodeURIComponent(serial)}`));
    ws.binaryType = 'arraybuffer';
    S.logs.ws = ws;
    S.logs.status = 'connecting';
    ws.onopen = () => { if (S.logs.ws === ws) { S.logs.status = 'streaming'; renderLogToolbar(); } };
    ws.onmessage = (ev) => {
      if (S.logs.ws !== ws) return;
      if (typeof ev.data === 'string') {
        let m; try { m = JSON.parse(ev.data); } catch { return; }
        if (m.t === 'exit') setLogStatus('ended');
        else if (m.t === 'error') { setLogStatus('error'); toast(m.message || 'logcat failed', 'err'); }
        return;
      }
      S.logs.pending += new TextDecoder().decode(new Uint8Array(ev.data));
      const parts = S.logs.pending.split('\n');
      S.logs.pending = parts.pop() || '';
      if (!parts.length) return;
      const newLines = parts.map((l) => parseLogLine(l.replace(/\r$/, '')));
      S.logs.lines.push(...newLines);
      if (S.logs.lines.length > 6000) S.logs.lines.splice(0, S.logs.lines.length - 6000);
      if (!S.logs.paused) appendLogLines(newLines);
    };
    ws.onclose = () => {
      if (S.logs.ws === ws) {
        S.logs.ws = null;
        if (S.logs.status === 'streaming' || S.logs.status === 'connecting') setLogStatus('ended');
      }
    };
    ws.onerror = () => {};
  }

  // ---------------------------------------------------------------- modal: connect / pair
  function openModal() {
    S.modal = 'connect';
    S.connResult = null;
    S.disco = { loading: false, items: [], error: null };
    renderModal();
    scanNetwork();
  }

  function closeModal() {
    S.modal = null;
    $('#modal-root').innerHTML = '';
  }

  function renderModal() {
    if (S.modal !== 'connect') return;
    $('#modal-root').innerHTML = `
      <div class="modal-backdrop" data-backdrop>
        <div class="modal" role="dialog" aria-modal="true" aria-label="Connect over Wi-Fi">
          <div class="modal-head">
            <h3>Connect over Wi-Fi</h3>
            <button class="icon-btn" data-close-modal aria-label="Close">✕</button>
          </div>
          <div class="modal-body">
            <div class="modal-tabs segmented" id="conn-tabs">
              <button class="seg ${S.connTab === 'connect' ? 'active' : ''}" data-conn-tab="connect">Connect</button>
              <button class="seg ${S.connTab === 'pair' ? 'active' : ''}" data-conn-tab="pair">Pair new device</button>
            </div>
            <div id="conn-panel"></div>
          </div>
        </div>
      </div>`;
    renderConnPanel();
  }

  function renderConnPanel() {
    const panel = $('#conn-panel');
    if (!panel) return;
    const resultHtml = '<div class="modal-result" id="conn-result"></div>';
    if (S.connTab === 'connect') {
      panel.innerHTML = `
        <div class="field">
          <label for="conn-addr">Device address</label>
          <div class="modal-row">
            <input id="conn-addr" placeholder="192.168.1.42:5555" autocomplete="off" spellcheck="false">
            <button class="btn primary" id="conn-go">Connect</button>
          </div>
        </div>
        <div class="modal-note">The device must already listen on TCP/IP: run <code>adb tcpip 5555</code> over USB once, or use Android 11+ Wireless debugging (pair first, then enter the IP and port shown under “Wireless debugging”).</div>
        ${resultHtml}
        <div class="field"><label>Saved devices</label><div class="wifi-list" id="saved-modal-list"></div></div>
        <div class="field">
          <div class="field-head"><label>Devices on your network</label><button class="btn tiny ghost" id="disco-scan">Scan</button></div>
          <div class="wifi-list" id="disco-list"></div>
        </div>
        <div class="field"><label>Connected wireless devices</label><div class="wifi-list" id="wifi-list"></div></div>`;
    } else {
      panel.innerHTML = `
        <div class="field">
          <label for="pair-addr">Pairing address</label>
          <input id="pair-addr" placeholder="192.168.1.42:37000" autocomplete="off" spellcheck="false">
        </div>
        <div class="field">
          <label for="pair-code">Pairing code</label>
          <div class="modal-row">
            <input id="pair-code" placeholder="6-digit code" inputmode="numeric" autocomplete="off" spellcheck="false">
            <button class="btn primary" id="pair-go">Pair</button>
          </div>
        </div>
        <div class="modal-note">On the phone: <strong>Settings → Developer options → Wireless debugging → Pair device with pairing code</strong>. After pairing, switch to <em>Connect</em> and use the IP/port from the Wireless debugging screen.</div>
        ${resultHtml}`;
    }
    showConnResult();
    updateWifiList();
    renderDiscoList();
    renderSavedModal();
  }

  async function scanNetwork() {
    S.disco = { loading: true, items: [], error: null };
    renderDiscoList();
    const r = await api('/api/discover?timeout=2000');
    if (r.ok) S.disco = { loading: false, items: r.devices || [], error: null };
    else S.disco = { loading: false, items: [], error: r.error || 'Discovery failed' };
    renderDiscoList();
  }

  function renderDiscoList() {
    const list = $('#disco-list');
    if (!list) return;
    const d = S.disco;
    if (d.loading) {
      list.innerHTML = '<div class="modal-note"><span class="spinner" style="display:inline-block;vertical-align:middle;margin-right:6px"></span>Looking for devices with wireless debugging…</div>';
      return;
    }
    if (d.error) {
      list.innerHTML = `<div class="modal-note" style="color:#ff9c9c">${esc(d.error)}</div>`;
      return;
    }
    if (!d.items.length) {
      list.innerHTML = '<div class="modal-note">No wireless-debugging devices found. Make sure Wireless debugging is on and the phone is on the same Wi-Fi. If macOS asked, allow ADB Manager to find devices on your local network.</div>';
      return;
    }
    list.innerHTML = d.items.map((item) => {
      const addr = `${item.host}:${item.port}`;
      if (item.kind === 'pairing') {
        return `<div class="wifi-item">
          <span class="addr">${esc(item.name)}</span>
          <span class="pill amber">Pairing · ${esc(item.host)}:${item.port}</span>
          <button class="btn tiny" data-disco-pair="${esc(addr)}">Use to pair</button>
        </div>`;
      }
      return `<div class="wifi-item">
        <span class="addr">${esc(item.name)}</span>
        <span class="pill grey">${esc(addr)}</span>
        <button class="btn tiny primary" data-disco-connect="${esc(addr)}">Connect</button>
      </div>`;
    }).join('');
  }

  function showConnResult() {
    const el = $('#conn-result');
    if (!el) return;
    if (!S.connResult) {
      el.className = 'modal-result';
      el.textContent = '';
      return;
    }
    el.className = `modal-result ${S.connResult.ok ? 'ok' : 'err'}`;
    el.textContent = S.connResult.message;
  }

  function updateWifiList() {
    const list = $('#wifi-list');
    if (!list) return;
    const net = S.devices.filter((d) => d.connection === 'network');
    if (!net.length) {
      list.innerHTML = '<div class="modal-note">No wireless devices yet.</div>';
      return;
    }
    list.innerHTML = net.map((d) => `
      <div class="wifi-item">
        <span class="addr">${esc(d.serial)}</span>
        <span class="pill ${stateInfo(d.state).cls}">${esc(stateInfo(d.state).label)}</span>
        <button class="btn tiny ghost" data-disconnect="${esc(d.serial)}">Disconnect</button>
      </div>`).join('');
  }

  async function doConnect() {
    const input = $('#conn-addr');
    if (!input) return;
    const addr = input.value.trim();
    if (!addr) { input.focus(); return; }
    const btn = $('#conn-go');
    if (btn) btn.disabled = true;
    const r = await api('/api/devices/connect', { method: 'POST', body: JSON.stringify({ addr }) });
    if (btn) btn.disabled = false;
    S.connResult = { ok: !!r.ok, message: r.message || r.error || (r.ok ? 'Connected' : 'Connection failed') };
    showConnResult();
    if (r.ok) {
      input.value = '';
      toast('Connected', 'ok');
      refreshDevices();
    }
  }

  async function doPair() {
    const addr = $('#pair-addr')?.value.trim() || '';
    const code = $('#pair-code')?.value.trim() || '';
    if (!addr || !code) { S.connResult = { ok: false, message: 'Enter the pairing address and code' }; showConnResult(); return; }
    const btn = $('#pair-go');
    if (btn) btn.disabled = true;
    const r = await api('/api/devices/pair', { method: 'POST', body: JSON.stringify({ addr, code }) });
    if (btn) btn.disabled = false;
    S.connResult = { ok: !!r.ok, message: r.message || r.error || (r.ok ? 'Paired' : 'Pairing failed') };
    showConnResult();
    if (r.ok) toast('Paired — now connect with the Wireless debugging IP/port', 'ok');
  }

  async function doDisconnect(addr) {
    const r = await api('/api/devices/disconnect', { method: 'POST', body: JSON.stringify({ addr }) });
    S.connResult = { ok: !!r.ok, message: r.message || r.error || 'Disconnected' };
    showConnResult();
    refreshDevices();
  }

  async function connectAddress(addr, label) {
    const r = await api('/api/devices/connect', { method: 'POST', body: JSON.stringify({ addr }) });
    if (r.ok) {
      toast(`Connected to ${label || addr}`, 'ok');
      refreshDevices();
      // adb emits a brief 'offline' right after 'device' during connect; settle once more.
      setTimeout(refreshDevices, 900);
    } else {
      toast(`${label || addr}: ${r.message || r.error || 'connection failed'}`, 'err');
      refreshDevices();
    }
    return r;
  }

  async function addSaved() {
    const name = $('#saved-name').value.trim();
    const address = $('#saved-addr').value.trim();
    if (!address) { $('#saved-addr').focus(); return; }
    const r = await api('/api/saved', { method: 'POST', body: JSON.stringify({ name, address }) });
    if (r.ok) {
      S.saved = r.saved || [];
      $('#saved-name').value = '';
      $('#saved-addr').value = '';
      $('#saved-add-form').classList.add('hidden');
      renderSaved();
      toast('Saved device added', 'ok');
    } else {
      toast(r.error || 'Could not save device', 'err');
    }
  }

  async function removeSaved(address) {
    const r = await api('/api/saved/remove', { method: 'POST', body: JSON.stringify({ address }) });
    if (r.ok) {
      S.saved = r.saved || [];
      renderSaved();
    } else {
      toast(r.error || 'Could not remove saved device', 'err');
    }
  }

  function renderSaved() {
    const list = $('#saved-list');
    if (list) {
      if (!S.saved.length) {
        list.innerHTML = '<div class="device-empty">No saved devices</div>';
      } else {
        list.innerHTML = S.saved.map((d) => {
          const addr = `${d.host}:${d.port}`;
          const dev = S.devices.find((x) => x.serial === addr);
          const online = dev && dev.state === 'device';
          const action = online
            ? `<button class="btn tiny" data-saved-open="${esc(dev.serial)}">Open</button>`
            : `<button class="btn tiny primary" data-saved-connect="${esc(addr)}">Connect</button>`;
          const pill = dev ? `<span class="pill ${stateInfo(dev.state).cls}">${esc(stateInfo(dev.state).label)}</span>` : '';
          return `<div class="saved-item">
            <span class="dot ${online ? 'ok' : ''}"></span>
            <div class="s-main"><div class="s-name" dir="auto" title="${esc(d.name)}">${esc(d.name)}</div><div class="s-host">${esc(d.host)}</div></div>
            <div class="s-actions">${pill}${action}<button class="icon-btn" data-saved-remove="${esc(addr)}" title="Remove saved device" aria-label="Remove saved device">✕</button></div>
          </div>`;
        }).join('');
      }
    }
    renderSavedModal();
  }

  function renderSavedModal() {
    const list = $('#saved-modal-list');
    if (!list) return;
    if (!S.saved.length) {
      list.innerHTML = '<div class="modal-note">No saved devices yet. Add them from the sidebar.</div>';
      return;
    }
    list.innerHTML = S.saved.map((d) => {
      const addr = `${d.host}:${d.port}`;
      const dev = S.devices.find((x) => x.serial === addr);
      const online = dev && dev.state === 'device';
      return `<div class="wifi-item">
        <span class="addr">${esc(d.name)} · ${esc(addr)}</span>
        <button class="btn tiny ${online ? '' : 'primary'}" data-saved-connect="${esc(addr)}">${online ? 'Reconnect' : 'Connect'}</button>
      </div>`;
    }).join('');
  }

  async function refreshDevices() {
    const r = await api('/api/devices');
    if (r.ok && Array.isArray(r.devices)) {
      S.devices = r.devices;
      onDevicesChanged();
    }
  }

  async function setupAdb() {
    const a = S.adb;
    if (a.downloading) return;
    toast('Preparing ADB…', '');
    const r = await api('/api/adb/setup', { method: 'POST' });
    if (!r.ok) toast(r.error || 'ADB setup failed', 'err');
  }

  async function restartServer() {
    const r = await api('/api/adb/server/restart', { method: 'POST' });
    if (r.ok) toast('ADB server restarted', 'ok');
    else toast(r.error || 'Could not restart ADB server', 'err');
  }

  // ---------------------------------------------------------------- wiring
  function wire() {
    $('#open-connect').addEventListener('click', openModal);
    $('#saved-add-toggle').addEventListener('click', () => {
      const form = $('#saved-add-form');
      form.classList.toggle('hidden');
      if (!form.classList.contains('hidden')) $('#saved-name').focus();
    });
    $('#saved-add-btn').addEventListener('click', addSaved);
    for (const id of ['saved-name', 'saved-addr']) {
      $('#' + id).addEventListener('keydown', (e) => {
        if (e.key === 'Enter') { e.preventDefault(); addSaved(); }
        if (e.key === 'Escape') $('#saved-add-form').classList.add('hidden');
      });
    }
    $('#saved-list').addEventListener('click', (e) => {
      const con = e.target.closest('[data-saved-connect]');
      if (con) {
        const d = S.saved.find((x) => `${x.host}:${x.port}` === con.dataset.savedConnect);
        connectAddress(con.dataset.savedConnect, d ? d.name : '');
        return;
      }
      const open = e.target.closest('[data-saved-open]');
      if (open) { selectDevice(open.dataset.savedOpen); return; }
      const rm = e.target.closest('[data-saved-remove]');
      if (rm) removeSaved(rm.dataset.savedRemove);
    });
    $('#refresh-devices').addEventListener('click', (e) => {
      const btn = e.currentTarget;
      btn.classList.add('spinning');
      refreshDevices().finally(() => setTimeout(() => btn.classList.remove('spinning'), 350));
    });
    $('#device-list').addEventListener('click', (e) => {
      const item = e.target.closest('[data-serial]');
      if (item) selectDevice(item.dataset.serial);
    });
    $('#adb-status').addEventListener('click', (e) => {
      if (e.target.closest('[data-adb-setup]')) setupAdb();
      if (e.target.closest('[data-adb-restart]')) restartServer();
    });
    $('#empty-state').addEventListener('click', (e) => {
      if (e.target.closest('[data-adb-setup]')) setupAdb();
      if (e.target.closest('[data-open-connect]')) openModal();
      if (e.target.closest('[data-refresh-empty]')) refreshDevices();
    });

    $('#tabs').addEventListener('click', (e) => {
      const tab = e.target.closest('[data-tab]');
      if (tab) setTab(tab.dataset.tab);
    });

    $('#pkg-filter').addEventListener('click', (e) => {
      const seg = e.target.closest('[data-kind]');
      if (!seg) return;
      const kind = seg.dataset.kind;
      if (S.packages.kind === kind) return;
      S.packages.kind = kind;
      S.packages.items = [];
      $$('#pkg-filter .seg').forEach((b) => b.classList.toggle('active', b.dataset.kind === kind));
      loadPackages();
    });
    $('#pkg-search').addEventListener('input', renderPackages);
    $('#pkg-refresh').addEventListener('click', loadPackages);
    $('#packages-list').addEventListener('click', (e) => {
      if (e.target.closest('[data-pkg-reload]')) { loadPackages(); return; }
      const menu = e.target.closest('[data-app-menu]');
      if (menu) { openPopover(menu, menu.dataset.appMenu); return; }
      const un = e.target.closest('[data-uninstall]');
      if (un) { S.packages.confirm = un.dataset.uninstall; renderPackages(); return; }
      const con = e.target.closest('[data-confirm]');
      if (con) { doUninstall(con.dataset.confirm, S.packages.kind === 'system'); return; }
      if (e.target.closest('[data-cancel]')) { S.packages.confirm = null; renderPackages(); }
    });

    const drop = $('#install-drop');
    const input = $('#apk-input');
    drop.addEventListener('click', () => input.click());
    drop.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); input.click(); }
    });
    input.addEventListener('change', () => {
      if (input.files && input.files[0]) setApk(input.files[0]);
      input.value = '';
    });
    drop.addEventListener('dragover', (e) => { e.preventDefault(); drop.classList.add('dragover'); });
    drop.addEventListener('dragleave', () => drop.classList.remove('dragover'));
    drop.addEventListener('drop', (e) => {
      e.preventDefault();
      drop.classList.remove('dragover');
      const file = e.dataTransfer?.files?.[0];
      if (file) setApk(file);
    });
    window.addEventListener('dragover', (e) => e.preventDefault());
    window.addEventListener('drop', (e) => e.preventDefault());
    $('#install-btn').addEventListener('click', startInstall);

    $('#shell-new').addEventListener('click', () => { ensureTerminal(); fitTerminal(); connectShell(); });
    $('#shell-clear').addEventListener('click', () => { if (S.shell.term) S.shell.term.clear(); });
    $('#shell-end').addEventListener('click', () => {
      const ws = S.shell.ws;
      if (ws && ws.readyState === WebSocket.OPEN) ws.send(JSON.stringify({ t: 'close' }));
    });

    $('#modal-root').addEventListener('click', (e) => {
      if (e.target.matches('[data-backdrop]')) { closeModal(); return; }
      if (e.target.closest('[data-close-modal]')) { closeModal(); return; }
      const tab = e.target.closest('[data-conn-tab]');
      if (tab) {
        S.connTab = tab.dataset.connTab;
        S.connResult = null;
        $$('#conn-tabs .seg').forEach((b) => b.classList.toggle('active', b.dataset.connTab === S.connTab));
        renderConnPanel();
        return;
      }
      if (e.target.closest('#disco-scan')) { scanNetwork(); return; }
      const scol = e.target.closest('#saved-modal-list [data-saved-connect]');
      if (scol) {
        const addr = scol.dataset.savedConnect;
        const d = S.saved.find((x) => `${x.host}:${x.port}` === addr);
        connectAddress(addr, d ? d.name : '');
        return;
      }
      const dc = e.target.closest('[data-disco-connect]');
      if (dc) {
        const input = $('#conn-addr');
        if (input) input.value = dc.dataset.discoConnect;
        doConnect();
        return;
      }
      const dp = e.target.closest('[data-disco-pair]');
      if (dp) {
        S.connTab = 'pair';
        S.connResult = null;
        $$('#conn-tabs .seg').forEach((b) => b.classList.toggle('active', b.dataset.connTab === 'pair'));
        renderConnPanel();
        const pa = $('#pair-addr');
        if (pa) { pa.value = dp.dataset.discoPair; $('#pair-code')?.focus(); }
        return;
      }
      if (e.target.closest('#conn-go')) { doConnect(); return; }
      if (e.target.closest('#pair-go')) { doPair(); return; }
      const disc = e.target.closest('[data-disconnect]');
      if (disc) { doDisconnect(disc.dataset.disconnect); }
    });
    $('#modal-root').addEventListener('keydown', (e) => {
      if (e.key === 'Escape') { closeModal(); return; }
      if (e.key !== 'Enter') return;
      if (e.target.id === 'conn-addr') { e.preventDefault(); doConnect(); }
      if (e.target.id === 'pair-addr' || e.target.id === 'pair-code') { e.preventDefault(); doPair(); }
    });
    document.addEventListener('keydown', (e) => { if (e.key === 'Escape' && S.modal) closeModal(); });

    // Overview quick actions & stats retry
    $('#quick-actions').addEventListener('click', (e) => {
      const btn = e.target.closest('[data-action]');
      if (!btn) return;
      const action = btn.dataset.action;
      if (action === 'screenshot') { openScreenshot(); return; }
      if (btn.dataset.confirm) {
        confirmDialog({
          title: btn.dataset.confirm,
          message: action === 'poweroff' ? 'The device will shut down completely.' : 'The device will reboot.',
          confirmLabel: btn.dataset.action === 'poweroff' ? 'Power off' : 'Continue',
          danger: action === 'poweroff',
          onConfirm: () => doControl(action),
        });
      } else {
        doControl(action);
      }
    });
    $('#stats-grid').addEventListener('click', (e) => {
      if (e.target.closest('[data-stats-reload]')) loadStats();
    });

    // Files
    $('#files-up').addEventListener('click', () => {
      const p = S.files.path;
      if (p && p !== '/') loadFiles(p.replace(/\/[^/]+\/?$/, '') || '/');
    });
    $('#files-go').addEventListener('click', () => loadFiles($('#files-path').value));
    $('#files-path').addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); loadFiles(e.target.value); } });
    $('#files-refresh').addEventListener('click', () => loadFiles(S.files.path));
    $('#files-upload').addEventListener('click', () => $('#files-input').click());
    $('#files-input').addEventListener('change', (e) => {
      if (e.target.files && e.target.files.length) uploadFiles(e.target.files);
      e.target.value = '';
    });
    $('#files-mkdir').addEventListener('click', () => {
      if (!S.selected) return;
      promptDialog({
        title: 'New folder',
        label: `Folder name in ${S.files.path}`,
        placeholder: 'folder name',
        confirmLabel: 'Create',
        onOk: async (name) => {
          const serial = S.selected;
          const target = joinPath(S.files.path, name);
          const r = await api(`/api/devices/${encodeURIComponent(serial)}/files/mkdir`, { method: 'POST', body: JSON.stringify({ path: target }) });
          if (r.ok) { toast('Folder created', 'ok'); loadFiles(S.files.path); }
          else toast(r.error || 'Could not create folder', 'err');
        },
      });
    });
    $('#files-list').addEventListener('click', (e) => {
      if (e.target.closest('[data-files-retry]')) { loadFiles(S.files.path); return; }
      const dl = e.target.closest('[data-file-download]');
      if (dl) { e.stopPropagation(); downloadFile(dl.dataset.fileDownload); return; }
      const del = e.target.closest('[data-file-delete]');
      if (del) {
        e.stopPropagation();
        const name = del.dataset.fileDelete;
        const remote = joinPath(S.files.path, name);
        confirmDialog({
          title: `Delete ${name}?`,
          message: `This permanently removes ${remote} from the device.`,
          confirmLabel: 'Delete',
          danger: true,
          onConfirm: async () => {
            const serial = S.selected;
            const r = await api(`/api/devices/${encodeURIComponent(serial)}/files/delete`, { method: 'POST', body: JSON.stringify({ path: remote }) });
            if (r.ok) { toast('Deleted', 'ok'); loadFiles(S.files.path); }
            else toast(r.error || 'Delete failed', 'err');
          },
        });
        return;
      }
      const row = e.target.closest('.file-row');
      if (row && row.dataset.dir === '1') loadFiles(joinPath(S.files.path, row.dataset.file));
    });
    const filesCard = $('#files-card');
    filesCard.addEventListener('dragover', (e) => { e.preventDefault(); filesCard.classList.add('dragover'); });
    filesCard.addEventListener('dragleave', (e) => { if (!filesCard.contains(e.relatedTarget)) filesCard.classList.remove('dragover'); });
    filesCard.addEventListener('drop', (e) => {
      e.preventDefault();
      filesCard.classList.remove('dragover');
      if (e.dataTransfer && e.dataTransfer.files && e.dataTransfer.files.length) uploadFiles(e.dataTransfer.files);
    });

    // Logs
    $('#log-level').addEventListener('click', (e) => {
      const seg = e.target.closest('[data-level]');
      if (!seg) return;
      S.logs.level = seg.dataset.level;
      renderLogToolbar();
      renderLogView();
    });
    $('#log-search').addEventListener('input', (e) => {
      S.logs.search = e.target.value.trim().toLowerCase();
      renderLogView();
    });
    $('#log-pause').addEventListener('click', () => {
      S.logs.paused = !S.logs.paused;
      renderLogToolbar();
      if (!S.logs.paused) renderLogView();
    });
    $('#log-clear').addEventListener('click', () => {
      S.logs.lines = [];
      S.logs.pending = '';
      renderLogView();
    });

    // dialog keyboard + popover dismissal
    document.addEventListener('keydown', (e) => {
      if (e.key !== 'Escape') return;
      if ($('#dialog-root').innerHTML) { closeDialog(); return; }
      if (S.appMenu) closePopover();
    });
    document.addEventListener('click', (e) => {
      if (!S.appMenu) return;
      if (S.appMenu.el.contains(e.target)) return;
      if (e.target.closest && e.target.closest('[data-app-menu]')) return;
      closePopover();
    });

    window.addEventListener('resize', () => { if (S.tab === 'shell') fitTerminal(); });
    if (window.ResizeObserver) {
      const ro = new ResizeObserver(() => { if (S.tab === 'shell') fitTerminal(); });
      ro.observe($('#terminal'));
    }
  }

  async function init() {
    wire();
    try {
      const r = await api('/api/status');
      if (r && r.devices) {
        S.devices = r.devices;
        S.adb = r.adb || S.adb;
        if (Array.isArray(r.saved)) S.saved = r.saved;
      }
      renderSaved();
    } catch {}
    renderAdbStatus();
    renderEmpty();
    renderDeviceList();
    onDevicesChanged();
    connectEvents();
    if ('serviceWorker' in navigator && location.protocol.startsWith('http')) {
      navigator.serviceWorker.register('/sw.js').catch(() => {});
    }
  }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', init);
  else init();
})();
