(() => {
  'use strict';

  // ---------------------------------------------------------------- helpers
  const TOKEN = new URLSearchParams(location.search).get('token') || sessionStorage.getItem('adb_token') || '';
  if (TOKEN) sessionStorage.setItem('adb_token', TOKEN);

  const $ = (sel, root = document) => root.querySelector(sel);
  const $$ = (sel, root = document) => [...root.querySelectorAll(sel)];
  const esc = (v) => String(v ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  const fmtBytes = (n) => {
    if (!Number.isFinite(n)) return '';
    if (n < 1024) return `${n} B`;
    if (n < 1048576) return `${(n / 1024).toFixed(1)} KB`;
    if (n < 1073741824) return `${(n / 1048576).toFixed(1)} MB`;
    return `${(n / 1073741824).toFixed(2)} GB`;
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
    tab: 'apps',
    overview: null,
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
    S.packages = { kind: S.packages.kind, items: [], loading: false, error: null, confirm: null, busy: null };
    S.apk = null;
    S.job = null;
    S.uploading = false;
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
      }
    }
  }

  function refreshDeviceData() {
    const dev = getDevice(S.selected);
    if (!dev || dev.state !== 'device') return;
    loadOverview();
    loadPackages();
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
        <h2>${esc(name)}</h2>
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
    if (tab === 'shell') {
      requestAnimationFrame(() => {
        ensureTerminal();
        fitTerminal();
        if (!S.shell.ws || S.shell.serial !== S.selected) connectShell();
      });
    }
  }

  function setTabUI() {
    $$('#tabs .tab').forEach((b) => b.classList.toggle('active', b.dataset.tab === S.tab));
    $('#tab-apps').classList.toggle('hidden', S.tab !== 'apps');
    $('#tab-shell').classList.toggle('hidden', S.tab !== 'shell');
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
        actions = `<button class="btn tiny danger" data-uninstall="${esc(pkg)}">${isSystem ? 'Remove for user 0' : 'Uninstall'}</button>`;
      }
      return `
        <div class="pkg-row">
          <div class="pkg-main">
            <div class="pkg-name">${esc(pkg)}</div>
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
            <div class="s-main"><div class="s-name" title="${esc(d.name)}">${esc(d.name)}</div><div class="s-host">${esc(d.host)}</div></div>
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
