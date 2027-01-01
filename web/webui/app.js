(() => {
  'use strict';

  const QUICK_COMMANDS = [
    'miniapp_cli list',
    'miniapp_cli blacklist',
    'rescue-ctl slot-info',
    'lsblk',
    'df -h',
    'mount',
    'dmesg | tail -n 50',
    'cat /run/rescue_device.json',
  ];

  const TOKEN = (document.querySelector('meta[name="pen-token"]') || {}).content || '';
  const $ = (id) => document.getElementById(id);

  const state = {
    platform: 'windows',
    profiles: [],
    blacklist: [],
    device: null,
    rescueState: null,
    dataTransport: 'ADB',
    booting: false,
    wasRescueReady: false,
    bootLogs: [],
    installedAppsState: null,
    appsFilter: 'third',
    appsSearch: '',
    backupCatalog: null,
    backupSelected: new Set(),
    backupAbort: null,
    lastChecksum: null,
    breadcrumbs: [{ label: 'Partitions', remotePath: '/mnt/rescue_root' }],
    explorerEntries: [],
    terminalCwd: '/',
    terminalHistory: [],
    terminalCmdStack: [],
    terminalCmdIdx: -1,
    terminalBusy: false,
  };

  let toastTimer = null;
  function showToast(msg) {
    const el = $('toast');
    el.textContent = msg;
    el.classList.remove('hidden');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.classList.add('hidden'), 3400);
  }

  function escapeHtml(s) {
    return String(s ?? '')
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;');
  }

  function formatBytes(bytes) {
    const n = Number(bytes || 0);
    if (!Number.isFinite(n) || n <= 0) return '0 B';
    const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
    let v = n;
    let idx = 0;
    while (v >= 1024 && idx < units.length - 1) {
      v /= 1024;
      idx++;
    }
    return `${idx === 0 ? v : v.toFixed(2)} ${units[idx]}`;
  }

  async function copyText(text, label = '已复制到剪贴板') {
    try {
      await navigator.clipboard.writeText(text);
      showToast(label);
    } catch {
      showToast('复制失败，请手动选中复制');
    }
  }

  async function apiJson(path, { method = 'GET', body = null, headers = {} } = {}) {
    const hdrs = { 'X-Pen-Token': TOKEN, ...headers };
    let payload = body;
    if (body !== null && !(body instanceof Uint8Array) && !(body instanceof ArrayBuffer) && !(body instanceof Blob) && typeof body !== 'string') {
      hdrs['Content-Type'] = 'application/json';
      payload = JSON.stringify(body);
    }
    const resp = await fetch(path, { method, headers: hdrs, body: payload, cache: 'no-store' });
    const text = await resp.text();
    let data = null;
    try {
      data = text ? JSON.parse(text) : {};
    } catch {
      if (!resp.ok) throw new Error(text || `HTTP ${resp.status}`);
      throw new Error('接口返回了无效 JSON');
    }
    if (!resp.ok || (data && data.error)) {
      throw new Error((data && data.error) || `HTTP ${resp.status}`);
    }
    return data;
  }

  function apiUploadBinary(path, fileOrBytes, onProgress) {
    return new Promise((resolve, reject) => {
      const xhr = new XMLHttpRequest();
      xhr.open('POST', path, true);
      xhr.setRequestHeader('X-Pen-Token', TOKEN);
      xhr.setRequestHeader('Content-Type', 'application/octet-stream');
      if (xhr.upload && onProgress) {
        xhr.upload.onprogress = (ev) => {
          if (ev.lengthComputable) onProgress(ev.loaded, ev.total);
        };
      }
      xhr.onload = () => {
        let data = {};
        try {
          data = xhr.responseText ? JSON.parse(xhr.responseText) : {};
        } catch {
          return reject(new Error(xhr.responseText || `HTTP ${xhr.status}`));
        }
        if (xhr.status >= 200 && xhr.status < 300 && !data.error) {
          resolve(data);
        } else {
          reject(new Error(data.error || `HTTP ${xhr.status}`));
        }
      };
      xhr.onerror = () => reject(new Error('本地 WebUI 网络请求中断'));
      xhr.send(fileOrBytes);
    });
  }

  function appendLocalLog(line) {
    const ts = new Date().toLocaleTimeString('zh-CN', { hour12: false });
    state.bootLogs.push(`[${ts}] ${line}`);
    if (state.bootLogs.length > 300) state.bootLogs = state.bootLogs.slice(-300);
    renderBootLogs();
  }

  function renderBootLogs() {
    const el = $('boot-log');
    el.textContent = state.bootLogs.length ? state.bootLogs.join('\n') : '等待操作...';
    el.scrollTop = el.scrollHeight;
  }

  function showModal({ title, bodyEl, buttons = [] }) {
    $('modal-title').textContent = title;
    const body = $('modal-body');
    body.innerHTML = '';
    body.appendChild(bodyEl);
    const footer = $('modal-footer');
    footer.innerHTML = '';
    for (const b of buttons) {
      const btn = document.createElement('button');
      btn.className = `btn ${b.cls || 'btn-ghost'}`;
      btn.textContent = b.label;
      if (b.disabled) btn.disabled = true;
      btn.addEventListener('click', () => b.onClick(closeModal));
      footer.appendChild(btn);
    }
    $('modal-backdrop').classList.remove('hidden');
  }

  const LEGAL_FALLBACK_SUMMARY = [
    'YoudaoPenToolbox (MIT License) — 独立第三方开源工具，非网易有道官方。',
    '与网易 / 网易有道及瑞芯微无任何隶属、合作或官方授权关系，产品名称与型号仅作兼容性说明。',
    '⚠️ 严肃风险警告：非官方第三方软件未经设备原厂商测试认证，可能改变设备原有体验、增加耗电、引发异常（甚至变砖）或影响官方保修，请确认由设备所有权人知情自愿操作。',
    '零固件漏洞利用、零改写 eMMC 引导、双端拦截付费黑名单 (8001782559140681, 退出码 52)、无 .amr 导出、零有道闭源二进制。',
    '完整说明请查阅同目录 THIRD_PARTY_NOTICES.md 与 LICENSE。',
  ].join('\n');

  const legalCache = { notices: null, license: null };

  async function openLegalModal() {
    const wrap = document.createElement('div');
    const tabs = document.createElement('div');
    tabs.className = 'legal-tabs';
    const btnNotices = document.createElement('button');
    btnNotices.className = 'filter-chip active';
    btnNotices.type = 'button';
    btnNotices.textContent = '免责与二进制开源溯源';
    const btnLicense = document.createElement('button');
    btnLicense.className = 'filter-chip';
    btnLicense.type = 'button';
    btnLicense.textContent = 'MIT LICENSE';
    tabs.appendChild(btnNotices);
    tabs.appendChild(btnLicense);

    const pre = document.createElement('pre');
    pre.className = 'legal-doc-pre';
    pre.textContent = '正在加载文档…';
    wrap.appendChild(tabs);
    wrap.appendChild(pre);

    let activeKey = 'notices';
    const renderActive = () => {
      btnNotices.classList.toggle('active', activeKey === 'notices');
      btnLicense.classList.toggle('active', activeKey === 'license');
      const txt = activeKey === 'notices' ? legalCache.notices : legalCache.license;
      pre.textContent = txt || LEGAL_FALLBACK_SUMMARY;
    };
    btnNotices.addEventListener('click', () => {
      activeKey = 'notices';
      renderActive();
    });
    btnLicense.addEventListener('click', () => {
      activeKey = 'license';
      renderActive();
    });

    const modalEl = document.querySelector('#modal-backdrop .modal');
    if (modalEl) modalEl.classList.add('modal-wide');
    showModal({
      title: '免责声明、MIT 许可与二进制组件开源溯源',
      bodyEl: wrap,
      buttons: [
        { label: '复制全文', cls: 'btn-secondary', onClick: () => copyText(pre.textContent, '已复制文档全文') },
        { label: '关闭', cls: 'btn-primary', onClick: (c) => c() },
      ],
    });

    if (legalCache.notices === null || legalCache.license === null) {
      try {
        const [nResp, lResp] = await Promise.all([
          fetch('/THIRD_PARTY_NOTICES.md', { cache: 'no-store' }),
          fetch('/LICENSE', { cache: 'no-store' }),
        ]);
        legalCache.notices = nResp.ok ? await nResp.text() : LEGAL_FALLBACK_SUMMARY;
        legalCache.license = lResp.ok ? await lResp.text() : LEGAL_FALLBACK_SUMMARY;
      } catch {
        legalCache.notices = LEGAL_FALLBACK_SUMMARY;
        legalCache.license = LEGAL_FALLBACK_SUMMARY;
      }
    }
    renderActive();
  }

  function closeModal() {
    const modalEl = document.querySelector('#modal-backdrop .modal');
    if (modalEl) modalEl.classList.remove('modal-wide');
    $('modal-backdrop').classList.add('hidden');
  }

  function makeIconNode(iconBase64, label) {
    if (iconBase64) {
      const img = document.createElement('img');
      img.className = 'app-icon';
      img.alt = label || '';
      img.src = `data:image/png;base64,${iconBase64}`;
      return img;
    }
    const div = document.createElement('div');
    div.className = 'app-icon';
    div.textContent = (label || '?').slice(0, 1).toUpperCase();
    return div;
  }

  function isRescueReady() {
    return Boolean(state.device && state.device.mode === 'RescueMtpAdb');
  }

  function renderProfiles() {
    const sel = $('select-profile');
    const current = sel.value;
    sel.innerHTML = '<option value="">自动智能探测 (RK3566 / RK3562)</option>';
    for (const p of state.profiles) {
      const opt = document.createElement('option');
      opt.value = p.id;
      opt.textContent = `${p.display_name} [${p.id}] (${p.soc})`;
      sel.appendChild(opt);
    }
    sel.value = current;
  }

  function renderDeviceState() {
    const dev = state.device;
    const ready = isRescueReady();
    const badge = $('conn-badge');

    if (ready) {
      badge.className = 'status-badge badge-ok';
      badge.textContent = `● 救援就绪 (${state.dataTransport || 'ADB'})`;
    } else if (dev) {
      badge.className = 'status-badge badge-warn';
      badge.textContent = `◐ ${dev.mode_label} (${dev.vid_pid_hex})`;
    } else if (state.booting) {
      badge.className = 'status-badge badge-warn';
      badge.textContent = '◐ 正在引导救援环境…';
    } else {
      badge.className = 'status-badge badge-idle';
      badge.textContent = '○ 未连接';
    }

    $('rescue-guide-card').classList.toggle('hidden', ready);
    $('rescue-ready-bar').classList.toggle('hidden', !ready);
    $('stock-adb-tip').classList.toggle('hidden', !(dev && dev.mode === 'StockAdb'));
    if (ready) {
      const rs = state.rescueState;
      const model = (rs && (rs.detected_board_model || rs.rescue_model)) || dev.product || 'Rockchip Rescue';
      $('ready-title').textContent = `${model} · 救援环境已就绪`;
      $('ready-meta').textContent = `VID:PID=${dev.vid_pid_hex}  序列号=${dev.serial || '-'}  通道=${state.dataTransport || 'ADB'}`;
    }

    const usbBody = $('usb-status-body');
    if (!dev) {
      usbBody.innerHTML = '<div class="empty-inline">未检测到已连接的词典笔设备。请将词典笔彻底关机，按住【功能键】插入 USB 数据线，之后点击右侧「一键启动内存救援环境」。</div>';
    } else {
      usbBody.innerHTML = `
        <dl class="usb-kv">
          <dt>当前模式</dt><dd><strong>${escapeHtml(dev.mode_label)}</strong></dd>
          <dt>VID:PID</dt><dd class="mono">${escapeHtml(dev.vid_pid_hex)}</dd>
          <dt>bcdUSB</dt><dd class="mono">${escapeHtml(dev.bcd_usb_hex)}</dd>
          <dt>产品名</dt><dd>${escapeHtml(dev.product || '-')}</dd>
          <dt>序列号</dt><dd class="mono">${escapeHtml(dev.serial || '-')}</dd>
        </dl>
      `;
    }

    // Stepper
    const stepMap = { Loader: 1, Maskrom: 2, Fastboot: 3, RescueMtpAdb: 4 };
    const activeIdx = dev ? (stepMap[dev.mode] || 0) : 0;
    document.querySelectorAll('#boot-stepper .step').forEach((el, idx) => {
      const stepNo = idx + 1;
      el.classList.toggle('done', activeIdx > stepNo || (activeIdx === 4 && stepNo === 4));
      el.classList.toggle('active', activeIdx === stepNo && activeIdx < 4);
    });

    $('btn-boot-start').disabled = state.booting || ready;
    $('btn-boot-start').textContent = ready
      ? '已处于内存救援环境'
      : state.booting
        ? '正在引导内存救援环境…'
        : '一键启动内存救援环境';

    const winMtpBtn = $('btn-open-win-mtp');
    if (winMtpBtn) {
      winMtpBtn.classList.toggle('hidden', state.platform !== 'windows');
      winMtpBtn.disabled = !ready;
    }

    const toggleBtn = (id, enabled) => {
      const el = $(id);
      if (el) el.disabled = !enabled;
    };
    toggleBtn('btn-slot-info', ready);
    toggleBtn('btn-remount-rw', ready);
    toggleBtn('btn-remount-ro', ready);
    toggleBtn('btn-reboot-menu', ready);
    toggleBtn('btn-refresh-apps', ready);
    toggleBtn('btn-refresh-backup', ready);
    toggleBtn('terminal-input', ready && !state.terminalBusy);
    toggleBtn('btn-terminal-run', ready && !state.terminalBusy);
    $('quick-hint').textContent = ready ? '救援模式已就绪，可直接执行操作' : '进入救援模式 (2207:0019) 后可用';

    $('apps-not-ready').classList.toggle('hidden', ready);
    $('apps-toolbar').classList.toggle('hidden', !ready);
    $('backup-not-ready').classList.toggle('hidden', ready);
    $('backup-content').classList.toggle('hidden', !ready);
    $('explorer-not-ready').classList.toggle('hidden', ready);
    $('explorer-content').classList.toggle('hidden', !ready);

    if (ready) {
      $('terminal-cwd').textContent = `uid=0 · cwd=${state.terminalCwd}`;
      if (state.terminalHistory.length === 0) {
        $('terminal-output').innerHTML = '<div class="term-muted">免授权 Root Shell 已就绪，请输入命令或点击上方快捷指令。</div>';
      }
    }
  }

  let pollInFlight = false;
  async function pollStatus() {
    if (pollInFlight) return;
    pollInFlight = true;
    try {
      const st = await apiJson('/api/status');
      state.booting = Boolean(st.booting);
      if (st.device !== undefined) state.device = st.device;
      if (st.rescue_state !== undefined) state.rescueState = st.rescue_state;
      if (st.data_transport) state.dataTransport = st.data_transport;

      if (Array.isArray(st.boot_logs) && st.boot_logs.length > 0) {
        state.bootLogs = st.boot_logs;
        renderBootLogs();
      }

      if (st.booting || (st.boot_percent && st.boot_percent > 0)) {
        $('boot-progress-wrap').classList.remove('hidden');
        const pct = Math.max(0, Math.min(100, Number(st.boot_percent || 0)));
        $('boot-progress-fill').style.width = `${pct}%`;
        $('boot-progress-text').textContent = `[${String(pct).padStart(3, ' ')}%] ${st.boot_message || ''}`;
      }

      if (st.boot_error && state.lastShownBootErr !== st.boot_error) {
        state.lastShownBootErr = st.boot_error;
        showToast(`引导失败: ${st.boot_error}`);
      } else if (!st.boot_error) {
        state.lastShownBootErr = null;
      }

      const nowReady = isRescueReady();
      const becameReady = nowReady && !state.wasRescueReady;
      const lostReady = !nowReady && state.wasRescueReady;
      state.wasRescueReady = nowReady;

      renderDeviceState();

      if (becameReady) {
        showToast('内存救援环境已就绪！');
        await Promise.allSettled([refreshInstalledApps(), refreshBackupList(), refreshExplorer()]);
      } else if (lostReady) {
        state.installedAppsState = null;
        state.backupCatalog = null;
        state.explorerEntries = [];
      }
    } catch {
      // transient poll error ignored
    } finally {
      pollInFlight = false;
    }
  }

  async function startBoot() {
    if (state.booting) return;
    const profileId = $('select-profile').value || null;
    try {
      state.lastShownBootErr = null;
      $('boot-progress-wrap').classList.remove('hidden');
      $('boot-progress-fill').style.width = '5%';
      $('boot-progress-text').textContent = '[  5%] 正在启动引导任务…';
      await apiJson('/api/boot', { method: 'POST', body: { profile_id: profileId } });
      state.booting = true;
      renderDeviceState();
      await pollStatus();
    } catch (err) {
      showToast(`启动引导失败: ${err.message}`);
    }
  }

  // ---- App Manager ----

  async function refreshInstalledApps() {
    if (!isRescueReady()) return;
    $('btn-refresh-apps').disabled = true;
    $('btn-refresh-apps').textContent = '刷新中…';
    try {
      const st = await apiJson('/api/apps?include_icons=1');
      state.installedAppsState = st;
      renderInstalledApps();
    } catch (err) {
      showToast(`读取应用列表失败: ${err.message}`);
    } finally {
      $('btn-refresh-apps').textContent = '刷新';
      $('btn-refresh-apps').disabled = !isRescueReady();
    }
  }

  function renderInstalledApps() {
    const st = state.installedAppsState;
    const listEl = $('apps-list');
    listEl.innerHTML = '';
    if (!st || !Array.isArray(st.apps)) return;

    const all = st.apps;
    const thirdCount = all.filter((a) => !a.isSystem).length;
    const sysCount = all.filter((a) => a.isSystem).length;
    $('count-third').textContent = String(thirdCount);
    $('count-all').textContent = String(all.length);
    $('count-sys').textContent = String(sysCount);
    $('apps-summary').textContent = `${st.deviceModel || '已连接设备'} · ${st.isTwoTier ? '双层存储 (RK3562)' : '单层存储 (RK3566)'} · 共 ${all.length} 个应用`;

    const q = state.appsSearch.trim().toLowerCase();
    const filtered = all.filter((a) => {
      if (state.appsFilter === 'third' && a.isSystem) return false;
      if (state.appsFilter === 'system' && !a.isSystem) return false;
      if (q && !String(a.name || '').toLowerCase().includes(q) && !String(a.appid || '').toLowerCase().includes(q)) return false;
      return true;
    });

    if (filtered.length === 0) {
      listEl.innerHTML = '<div class="empty-inline">当前筛选条件下没有应用。</div>';
      return;
    }

    for (const app of filtered) {
      const card = document.createElement('div');
      card.className = 'app-card';

      const top = document.createElement('div');
      top.className = 'app-card-top';
      top.appendChild(makeIconNode(app.iconBase64, app.name));

      const meta = document.createElement('div');
      meta.className = 'app-meta';
      const badgeHtml = app.isBlacklisted
        ? '<span class="chip chip-danger">付费黑名单</span>'
        : app.isSystem
          ? '<span class="chip chip-muted">系统预置</span>'
          : '<span class="chip chip-ok">第三方</span>';
      meta.innerHTML = `
        <div class="app-name-row"><span class="app-name">${escapeHtml(app.name)}</span>${badgeHtml}</div>
        <div class="muted small">v${escapeHtml(app.version)} · 槽位 ${escapeHtml(app.activeSlot || '-')}</div>
        <div class="muted small mono">${escapeHtml(app.appid)}</div>
      `;
      top.appendChild(meta);
      card.appendChild(top);

      const bottom = document.createElement('div');
      bottom.className = 'app-card-bottom';
      if (app.canToggleDesktop) {
        const lbl = document.createElement('label');
        lbl.className = 'switch-label';
        const cb = document.createElement('input');
        cb.type = 'checkbox';
        cb.checked = Boolean(app.showOnDesktop);
        cb.addEventListener('change', async () => {
          cb.disabled = true;
          try {
            await apiJson('/api/apps/desktop', { method: 'POST', body: { appid: app.appid, show: cb.checked } });
            app.showOnDesktop = cb.checked;
            showToast(`已${cb.checked ? '开启' : '隐藏'}「${app.name}」桌面显示`);
          } catch (err) {
            cb.checked = !cb.checked;
            showToast(`切换桌面显示失败: ${err.message}`);
          } finally {
            cb.disabled = false;
          }
        });
        lbl.appendChild(cb);
        lbl.appendChild(document.createTextNode('桌面显示'));
        bottom.appendChild(lbl);
      } else {
        const sp = document.createElement('span');
        sp.className = 'muted small';
        sp.textContent = app.isSystem ? '系统受保护（禁删）' : '桌面由系统管理';
        bottom.appendChild(sp);
      }

      if (app.canUninstall) {
        const btn = document.createElement('button');
        btn.className = 'btn btn-ghost btn-sm';
        btn.textContent = '卸载';
        btn.addEventListener('click', () => openUninstallModal(app));
        bottom.appendChild(btn);
      } else {
        const btn = document.createElement('button');
        btn.className = 'btn btn-ghost btn-sm';
        btn.textContent = '已锁定';
        btn.disabled = true;
        bottom.appendChild(btn);
      }
      card.appendChild(bottom);
      listEl.appendChild(card);
    }
  }

  function openUninstallModal(app) {
    const wrap = document.createElement('div');
    wrap.innerHTML = `
      <p class="mono small">appid: ${escapeHtml(app.appid)}<br>版本: v${escapeHtml(app.version)}</p>
      <label class="switch-label"><input id="chk-purge-data" type="checkbox"> 同时清除应用数据 (--purge-data)</label>
      ${app.isBlacklisted ? '<p class="preview-err">提示：该应用属于付费应用黑名单，卸载后无法通过本工具箱一键重装。</p>' : ''}
    `;
    showModal({
      title: `确认卸载「${app.name}」`,
      bodyEl: wrap,
      buttons: [
        { label: '取消', cls: 'btn-ghost', onClick: (close) => close() },
        {
          label: '确认卸载',
          cls: 'btn-danger',
          onClick: async (close) => {
            const purge = Boolean(wrap.querySelector('#chk-purge-data').checked);
            close();
            try {
              await apiJson('/api/apps/uninstall', { method: 'POST', body: { appid: app.appid, purge_data: purge } });
              showToast(`已卸载「${app.name}」`);
              await refreshInstalledApps();
            } catch (err) {
              showToast(`卸载失败: ${err.message}`);
            }
          },
        },
      ],
    });
  }

  async function handleSelectedAmrFiles(fileList) {
    const files = Array.from(fileList || []).filter(Boolean);
    if (files.length === 0) return;

    const existingMap = new Map();
    if (state.installedAppsState && Array.isArray(state.installedAppsState.apps)) {
      for (const a of state.installedAppsState.apps) existingMap.set(a.appid, a.version);
    }

    const previews = [];
    for (const file of files) {
      try {
        const p = await apiUploadBinary('/api/amr/inspect', file);
        const blocked = Boolean(p.blacklisted || p.coreProtected);
        previews.push({
          file,
          preview: p,
          existingVersion: existingMap.get(p.appid) || null,
          blocked,
          selected: !blocked,
          error: null,
        });
      } catch (err) {
        previews.push({
          file,
          preview: null,
          existingVersion: null,
          blocked: true,
          selected: false,
          error: err.message || String(err),
        });
      }
    }

    const ready = isRescueReady();
    const listWrap = document.createElement('div');
    listWrap.className = 'preview-list';
    const riskNotice = document.createElement('div');
    riskNotice.className = 'risk-warning-inline';
    riskNotice.innerHTML = '<strong>⚠️ 严肃风险警告：</strong>非官方第三方软件未经设备原厂商测试认证，可能改变设备原有体验、增加耗电、引发系统异常（甚至变砖）或影响官方保修，请确认由设备所有权人知情自愿操作。';
    listWrap.appendChild(riskNotice);

    const confirmBtnState = { count: previews.filter((x) => x.selected && !x.blocked).length };
    const updateConfirm = () => {
      const cbtn = $('modal-footer').querySelector('.btn-primary');
      if (cbtn) {
        confirmBtnState.count = previews.filter((x) => x.selected && !x.blocked).length;
        cbtn.disabled = !ready || confirmBtnState.count === 0;
        cbtn.textContent = ready ? `确认安装 (${confirmBtnState.count})` : '请先进入救援模式';
      }
    };

    for (const item of previews) {
      const row = document.createElement('div');
      row.className = `preview-item${item.blocked ? ' blocked' : ''}`;
      if (previews.length > 1) {
        const cb = document.createElement('input');
        cb.type = 'checkbox';
        cb.checked = item.selected;
        cb.disabled = item.blocked;
        cb.addEventListener('change', () => {
          item.selected = cb.checked;
          updateConfirm();
        });
        row.appendChild(cb);
      }

      const p = item.preview;
      row.appendChild(makeIconNode(p ? p.iconBase64 : null, p ? p.appName : item.file.name));
      const info = document.createElement('div');
      info.style.flex = '1';
      if (p) {
        let extra = '';
        if (item.existingVersion && !item.blocked) {
          extra += `<div><span class="chip chip-primary">升级: v${escapeHtml(item.existingVersion)} → v${escapeHtml(p.version)}</span></div>`;
        }
        if (Array.isArray(p.detectedAbis) && p.detectedAbis.length > 0) {
          extra += `<div class="muted small">原生库架构: ${escapeHtml(p.detectedAbis.join(', '))}${p.certFileCount > 0 ? ` · 含 cert(${p.certFileCount})` : ''}</div>`;
        }
        if (p.blacklisted) {
          extra += `<div class="preview-err">已拦截：${escapeHtml(p.blacklistReason || '付费应用黑名单，禁止安装')}</div>`;
        } else if (p.coreProtected) {
          extra += `<div class="preview-err">已拦截：${escapeHtml(p.coreProtectedReason || '核心系统应用受保护')}</div>`;
        }
        info.innerHTML = `
          <strong>${escapeHtml(p.appName)}</strong>
          <div class="muted small mono">${escapeHtml(p.appid)} · v${escapeHtml(p.version)} · ${formatBytes(p.fileSize)}</div>
          ${extra}
        `;
      } else {
        info.innerHTML = `<strong>${escapeHtml(item.file.name)}</strong><div class="preview-err">解析失败：${escapeHtml(item.error)}</div>`;
      }
      row.appendChild(info);
      listWrap.appendChild(row);
    }

    showModal({
      title: `安装包预检 (${previews.length})`,
      bodyEl: listWrap,
      buttons: [
        { label: '取消', cls: 'btn-ghost', onClick: (close) => close() },
        {
          label: ready ? `确认安装 (${confirmBtnState.count})` : '请先进入救援模式',
          cls: 'btn-primary',
          disabled: !ready || confirmBtnState.count === 0,
          onClick: async (close) => {
            close();
            const targets = previews.filter((x) => x.selected && !x.blocked);
            await installAmrQueue(targets);
          },
        },
      ],
    });
  }

  async function installAmrQueue(targets) {
    const card = $('apps-transfer-card');
    const titleEl = $('apps-transfer-title');
    const metaEl = $('apps-transfer-meta');
    const fillEl = $('apps-transfer-fill');
    card.classList.remove('hidden');

    let okCount = 0;
    for (let i = 0; i < targets.length; i++) {
      const t = targets[i];
      const name = t.preview ? t.preview.appName : t.file.name;
      titleEl.textContent = `正在推送并离线安装 (${i + 1}/${targets.length}): ${name}`;
      fillEl.style.width = '0%';
      metaEl.textContent = '正在上传至本地救援通道…';
      try {
        await apiUploadBinary(`/api/apps/install?name=${encodeURIComponent(t.file.name)}`, t.file, (sent, total) => {
          const pct = total > 0 ? Math.min(95, Math.floor((sent / total) * 95)) : 0;
          fillEl.style.width = `${pct}%`;
          metaEl.textContent = `${formatBytes(sent)} / ${formatBytes(total)}（上传完成后自动解包校验安装）`;
        });
        fillEl.style.width = '100%';
        okCount++;
      } catch (err) {
        showToast(`安装「${name}」失败: ${err.message}`);
      }
    }
    card.classList.add('hidden');
    if (okCount > 0) {
      showToast(`安装完成 (${okCount}/${targets.length})`);
      await refreshInstalledApps();
    }
  }

  function openBlacklistModal() {
    const wrap = document.createElement('div');
    wrap.innerHTML = '<p class="muted small">为保护社区付费应用开发者权益，以下应用在本地预检与救援固件 <code>miniapp_cli</code> 双端均禁止一键/离线安装：</p>';
    const ul = document.createElement('ul');
    for (const b of state.blacklist) {
      const li = document.createElement('li');
      li.innerHTML = `<strong class="mono">${escapeHtml(b.appid)}</strong> — <strong>${escapeHtml(b.name)}</strong><div class="muted small">${escapeHtml(b.reason)}</div>`;
      ul.appendChild(li);
    }
    wrap.appendChild(ul);
    showModal({
      title: '内置付费应用黑名单',
      bodyEl: wrap,
      buttons: [{ label: '关闭', cls: 'btn-primary', onClick: (c) => c() }],
    });
  }

  // ---- Backup & Logs ----

  async function refreshBackupList() {
    if (!isRescueReady()) return;
    $('btn-refresh-backup').disabled = true;
    $('btn-refresh-backup').textContent = '刷新中…';
    try {
      const cat = await apiJson('/api/backup/catalog');
      state.backupCatalog = cat;
      state.backupSelected.clear();
      $('backup-transport-meta').textContent = `当前备份通道: ${cat.transport}（流式直写磁盘，>4 GiB 安全，服务端同步计算 SHA-256）`;
      renderBackupCatalog();
    } catch (err) {
      showToast(`读取备份列表失败: ${err.message}`);
    } finally {
      $('btn-refresh-backup').textContent = '刷新列表';
      $('btn-refresh-backup').disabled = !isRescueReady();
    }
  }

  function buildBackupStreamUrl(item) {
    const params = new URLSearchParams();
    params.set('kind', item.kind);
    params.set('name', item.name);
    params.set('size', String(item.size || 0));
    if (item.dev_path) params.set('dev_path', item.dev_path);
    if (item.remote_path) params.set('remote_path', item.remote_path);
    if (item.mtp_handle) params.set('mtp_handle', String(item.mtp_handle));
    params.set('token', TOKEN);
    return `/api/backup/stream?${params.toString()}`;
  }

  function renderBackupCatalog() {
    const cat = state.backupCatalog;
    if (!cat) return;

    const logsEl = $('backup-logs-list');
    logsEl.innerHTML = '';
    for (const item of cat.logs) {
      const row = document.createElement('div');
      row.className = 'row-card';
      row.innerHTML = `
        <div class="row-left"><div class="row-text"><div class="row-title">${escapeHtml(item.full_path || item.name)}</div><div class="muted small">${formatBytes(item.size)}</div></div></div>
        <div class="btn-group"></div>
      `;
      const btns = row.querySelector('.btn-group');
      const viewBtn = document.createElement('button');
      viewBtn.className = 'btn btn-ghost btn-sm';
      viewBtn.textContent = '查看';
      viewBtn.addEventListener('click', () => openTextModalForBackupOrExplorer(item, false));
      const dlBtn = document.createElement('button');
      dlBtn.className = 'btn btn-secondary btn-sm';
      dlBtn.textContent = '导出';
      dlBtn.addEventListener('click', () => exportSingleBackupItem(item));
      btns.append(viewBtn, dlBtn);
      logsEl.appendChild(row);
    }

    const wholeEl = $('backup-whole-list');
    wholeEl.innerHTML = '';
    for (const item of cat.whole_images) {
      const row = document.createElement('div');
      row.className = 'row-card';
      row.innerHTML = `
        <div class="row-left"><div class="row-text"><div class="row-title">${escapeHtml(item.name)}</div><div class="muted small">${formatBytes(item.size)}</div></div></div>
        <button class="btn btn-primary btn-sm">导出</button>
      `;
      row.querySelector('button').addEventListener('click', () => exportSingleBackupItem(item));
      wholeEl.appendChild(row);
    }

    const partEl = $('backup-part-list');
    partEl.innerHTML = '';
    $('backup-part-count').textContent = String(cat.part_images.length);
    updateBatchButton();

    for (const item of cat.part_images) {
      const row = document.createElement('div');
      row.className = 'row-card';
      const left = document.createElement('div');
      left.className = 'row-left';
      const cb = document.createElement('input');
      cb.type = 'checkbox';
      cb.checked = state.backupSelected.has(item.name);
      cb.addEventListener('change', () => {
        if (cb.checked) state.backupSelected.add(item.name);
        else state.backupSelected.delete(item.name);
        updateBatchButton();
      });
      const txt = document.createElement('div');
      txt.className = 'row-text';
      txt.innerHTML = `<div class="row-title">${escapeHtml(item.name)}</div><div class="muted small">${formatBytes(item.size)}</div>`;
      left.append(cb, txt);
      const btn = document.createElement('button');
      btn.className = 'btn btn-secondary btn-sm';
      btn.textContent = '导出';
      btn.addEventListener('click', () => exportSingleBackupItem(item));
      row.append(left, btn);
      partEl.appendChild(row);
    }
  }

  function updateBatchButton() {
    const btn = $('btn-backup-batch');
    const n = state.backupSelected.size;
    btn.classList.toggle('hidden', n === 0);
    btn.textContent = `批量导出选中 (${n})`;
  }

  async function streamUrlToWritable(url, writable, totalSize, signal, onProgress) {
    const resp = await fetch(url, { signal, cache: 'no-store' });
    if (!resp.ok) {
      const errText = await resp.text();
      throw new Error(errText || `HTTP ${resp.status}`);
    }
    const reader = resp.body.getReader();
    const startMs = Date.now();
    let doneBytes = 0;
    let lastEmit = 0;
    try {
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        await writable.write(value);
        doneBytes += value.byteLength;
        const now = Date.now();
        if (onProgress && (now - lastEmit >= 120 || doneBytes >= totalSize)) {
          lastEmit = now;
          const speed = Math.floor(doneBytes / Math.max(0.001, (now - startMs) / 1000));
          onProgress(doneBytes, totalSize || doneBytes, speed);
        }
      }
      await writable.close();
      return doneBytes;
    } catch (err) {
      try { await writable.abort(); } catch {}
      throw err;
    }
  }

  async function showLatestServerChecksum(fallbackName) {
    try {
      const cs = await apiJson('/api/backup/last-checksum');
      if (cs && cs.sha256) {
        state.lastChecksum = cs;
        $('checksum-name').textContent = `最近完成: ${cs.name || fallbackName} (${formatBytes(cs.bytes)})`;
        $('checksum-value').textContent = `SHA-256: ${cs.sha256}`;
        $('backup-checksum-card').classList.remove('hidden');
      }
    } catch {}
  }

  async function exportSingleBackupItem(item) {
    if (state.backupAbort) {
      showToast('已有导出任务正在进行');
      return;
    }
    const url = buildBackupStreamUrl(item);

    if (typeof window.showSaveFilePicker === 'function') {
      let handle;
      try {
        handle = await window.showSaveFilePicker({ suggestedName: item.name });
      } catch (err) {
        if (err && err.name === 'AbortError') return;
        throw err;
      }
      const ac = new AbortController();
      state.backupAbort = ac;
      $('backup-transfer-card').classList.remove('hidden');
      $('backup-transfer-title').textContent = `导出: ${item.name}`;
      $('backup-transfer-fill').style.width = '0%';
      $('backup-transfer-meta').textContent = '准备中…';
      try {
        const writable = await handle.createWritable();
        await streamUrlToWritable(url, writable, item.size || 0, ac.signal, (done, total, speed) => {
          const pct = total > 0 ? Math.min(100, Math.floor((done / total) * 100)) : 0;
          $('backup-transfer-fill').style.width = `${pct}%`;
          $('backup-transfer-meta').textContent = `${formatBytes(done)} / ${formatBytes(total)}  (${formatBytes(speed)}/s)`;
        });
        await showLatestServerChecksum(item.name);
        showToast(`导出完成: ${item.name}`);
      } catch (err) {
        if (!ac.signal.aborted) showToast(`导出失败: ${err.message}`);
        else showToast('已取消导出');
      } finally {
        state.backupAbort = null;
        $('backup-transfer-card').classList.add('hidden');
      }
      return;
    }

    // Fallback for browsers without File System Access API: native HTTP streaming download (>4 GiB safe)
    const a = document.createElement('a');
    a.href = url;
    a.download = item.name;
    document.body.appendChild(a);
    a.click();
    a.remove();
    showToast(`已由浏览器接管流式下载: ${item.name}`);
  }

  async function runBatchExport() {
    if (!state.backupCatalog || state.backupAbort) return;
    const targets = state.backupCatalog.part_images.filter((it) => state.backupSelected.has(it.name));
    if (targets.length === 0) return;

    if (typeof window.showDirectoryPicker !== 'function') {
      for (const it of targets) {
        const a = document.createElement('a');
        a.href = buildBackupStreamUrl(it);
        a.download = it.name;
        document.body.appendChild(a);
        a.click();
        a.remove();
        await new Promise((r) => setTimeout(r, 400));
      }
      showToast(`已触发 ${targets.length} 个分区流式下载`);
      return;
    }

    let dirHandle;
    try {
      dirHandle = await window.showDirectoryPicker({ mode: 'readwrite' });
    } catch (err) {
      if (err && err.name === 'AbortError') return;
      showToast(`打开目标文件夹失败: ${err.message}`);
      return;
    }

    const ac = new AbortController();
    state.backupAbort = ac;
    $('backup-transfer-card').classList.remove('hidden');
    try {
      let doneCount = 0;
      for (const it of targets) {
        if (ac.signal.aborted) break;
        const fh = await dirHandle.getFileHandle(it.name, { create: true });
        const writable = await fh.createWritable();
        $('backup-transfer-title').textContent = `批量导出 (${doneCount + 1}/${targets.length}): ${it.name}`;
        $('backup-transfer-fill').style.width = '0%';
        await streamUrlToWritable(buildBackupStreamUrl(it), writable, it.size || 0, ac.signal, (done, total, speed) => {
          const pct = total > 0 ? Math.min(100, Math.floor((done / total) * 100)) : 0;
          $('backup-transfer-fill').style.width = `${pct}%`;
          $('backup-transfer-meta').textContent = `${formatBytes(done)} / ${formatBytes(total)}  (${formatBytes(speed)}/s)`;
        });
        doneCount++;
      }
      if (!ac.signal.aborted) {
        await showLatestServerChecksum(targets[targets.length - 1].name);
        showToast(`批量导出完成 (${doneCount} 个镜像)`);
      }
    } catch (err) {
      if (!ac.signal.aborted) showToast(`批量导出失败: ${err.message}`);
    } finally {
      state.backupAbort = null;
      $('backup-transfer-card').classList.add('hidden');
    }
  }

  // ---- Partition Explorer & Text Modal ----

  async function openTextModalForBackupOrExplorer(item, editable) {
    try {
      const q = item.kind === 'manifest'
        ? '/api/explorer/read-text?manifest=1'
        : `/api/explorer/read-text?path=${encodeURIComponent(item.remote_path)}`;
      const res = await apiJson(q);
      const content = res.content || '';
      const wrap = document.createElement('div');
      if (editable) {
        const ta = document.createElement('textarea');
        ta.className = 'textarea';
        ta.value = content;
        wrap.appendChild(ta);
        showModal({
          title: `编辑: ${item.name}`,
          bodyEl: wrap,
          buttons: [
            { label: '关闭', cls: 'btn-ghost', onClick: (c) => c() },
            {
              label: '保存',
              cls: 'btn-primary',
              onClick: async (close) => {
                close();
                try {
                  await apiJson('/api/explorer/write-text', {
                    method: 'POST',
                    body: { path: item.remote_path, content: ta.value, mode: item.mode || 0o644 },
                  });
                  showToast(`已保存 ${item.name}`);
                  await refreshExplorer();
                } catch (err) {
                  showToast(`保存失败: ${err.message}`);
                }
              },
            },
          ],
        });
      } else {
        const pre = document.createElement('pre');
        pre.className = 'log-box';
        pre.style.maxHeight = '60vh';
        pre.textContent = content || '(空文件)';
        wrap.appendChild(pre);
        showModal({
          title: item.full_path || item.remote_path || item.name,
          bodyEl: wrap,
          buttons: [
            { label: '复制内容', cls: 'btn-secondary', onClick: () => copyText(content, '内容已复制') },
            { label: '关闭', cls: 'btn-primary', onClick: (c) => c() },
          ],
        });
      }
    } catch (err) {
      showToast(`读取文件失败: ${err.message}`);
    }
  }

  async function refreshExplorer() {
    if (!isRescueReady()) return;
    const node = state.breadcrumbs[state.breadcrumbs.length - 1];
    const atRoot = state.breadcrumbs.length === 1;
    $('btn-explorer-up').classList.toggle('hidden', atRoot);
    $('btn-explorer-mkdir').classList.toggle('hidden', atRoot);
    $('label-explorer-upload').classList.toggle('hidden', atRoot);

    const crumbsEl = $('explorer-breadcrumbs');
    crumbsEl.innerHTML = '';
    state.breadcrumbs.forEach((b, idx) => {
      const btn = document.createElement('button');
      btn.className = 'crumb';
      btn.textContent = b.label;
      btn.addEventListener('click', () => {
        state.breadcrumbs = state.breadcrumbs.slice(0, idx + 1);
        refreshExplorer();
      });
      crumbsEl.appendChild(btn);
    });

    try {
      const res = await apiJson(`/api/explorer/list?path=${encodeURIComponent(node.remotePath)}`);
      const items = Array.isArray(res.entries) ? res.entries : [];
      state.explorerEntries = items;
      const listEl = $('explorer-list');
      listEl.innerHTML = '';
      if (items.length === 0) {
        listEl.innerHTML = '<div class="empty-inline">目录为空</div>';
        return;
      }
      for (const entry of items) {
        const row = document.createElement('div');
        row.className = 'row-card';
        const left = document.createElement('div');
        left.className = 'row-left clickable';
        left.innerHTML = `
          <div class="row-text">
            <div class="row-title">${entry.is_dir ? '[DIR] ' : ''}${escapeHtml(entry.name)}</div>
            <div class="muted small">${entry.is_dir ? '' : `${formatBytes(entry.size)} · `}<span class="${entry.read_only ? 'chip chip-danger' : 'chip chip-ok'}">${entry.read_only ? 'RO' : 'RW'}</span></div>
          </div>
        `;
        left.addEventListener('click', () => {
          if (entry.is_dir) {
            state.breadcrumbs.push({ label: entry.name, remotePath: entry.remote_path });
            refreshExplorer();
          } else {
            openTextModalForBackupOrExplorer(entry, !entry.read_only);
          }
        });

        const btns = document.createElement('div');
        btns.className = 'btn-group';
        if (!entry.is_dir) {
          const dlBtn = document.createElement('button');
          dlBtn.className = 'btn btn-ghost btn-sm';
          dlBtn.textContent = '下载';
          dlBtn.addEventListener('click', () => {
            exportSingleBackupItem({
              kind: 'file',
              name: entry.name,
              remote_path: entry.remote_path,
              size: entry.size,
            });
          });
          btns.appendChild(dlBtn);
        }
        if (!atRoot && !entry.read_only) {
          const renBtn = document.createElement('button');
          renBtn.className = 'btn btn-ghost btn-sm';
          renBtn.textContent = '重命名';
          renBtn.addEventListener('click', () => {
            const inp = document.createElement('input');
            inp.className = 'input';
            inp.value = entry.name;
            showModal({
              title: `重命名 ${entry.name}`,
              bodyEl: inp,
              buttons: [
                { label: '取消', cls: 'btn-ghost', onClick: (c) => c() },
                {
                  label: '确定',
                  cls: 'btn-primary',
                  onClick: async (close) => {
                    close();
                    try {
                      await apiJson('/api/explorer/rename', {
                        method: 'POST',
                        body: { path: entry.remote_path, new_name: inp.value },
                      });
                      await refreshExplorer();
                    } catch (err) {
                      showToast(`重命名失败: ${err.message}`);
                    }
                  },
                },
              ],
            });
          });
          const delBtn = document.createElement('button');
          delBtn.className = 'btn btn-ghost btn-sm';
          delBtn.textContent = '删除';
          delBtn.addEventListener('click', () => {
            const msg = document.createElement('p');
            msg.textContent = `确定要删除 ${entry.name} 吗？此操作将直接修改设备分区。`;
            showModal({
              title: '确认删除',
              bodyEl: msg,
              buttons: [
                { label: '取消', cls: 'btn-ghost', onClick: (c) => c() },
                {
                  label: '删除',
                  cls: 'btn-danger',
                  onClick: async (close) => {
                    close();
                    try {
                      await apiJson('/api/explorer/delete', {
                        method: 'POST',
                        body: { path: entry.remote_path },
                      });
                      await refreshExplorer();
                    } catch (err) {
                      showToast(`删除失败: ${err.message}`);
                    }
                  },
                },
              ],
            });
          });
          btns.append(renBtn, delBtn);
        }
        row.append(left, btns);
        listEl.appendChild(row);
      }
    } catch (err) {
      showToast(`读取目录失败: ${err.message}`);
    }
  }

  // ---- Terminal ----

  function renderTerminalHistory() {
    const out = $('terminal-output');
    out.innerHTML = '';
    if (state.terminalHistory.length === 0) {
      out.innerHTML = `<div class="term-muted">${isRescueReady() ? '免授权 Root Shell 已就绪，请输入命令或点击上方快捷指令。' : '等待进入救援模式 (2207:0019)...'}</div>`;
      return;
    }
    for (const item of state.terminalHistory) {
      const div = document.createElement('div');
      div.className = 'term-entry';
      div.innerHTML = `<div class="term-prompt">${escapeHtml(item.prompt)} ${escapeHtml(item.command)}</div>`;
      if (item.output) {
        const pre = document.createElement('div');
        pre.className = item.isError ? 'term-err' : '';
        pre.textContent = item.output;
        div.appendChild(pre);
      }
      out.appendChild(div);
    }
    out.scrollTop = out.scrollHeight;
  }

  async function runTerminalCommand(cmd) {
    const trimmed = String(cmd || '').trim();
    if (!trimmed || !isRescueReady() || state.terminalBusy) return;
    state.terminalBusy = true;
    state.terminalCmdStack.push(trimmed);
    state.terminalCmdIdx = state.terminalCmdStack.length;
    renderDeviceState();
    const prompt = `[rescue:${state.terminalCwd}]#`;
    try {
      const res = await apiJson('/api/terminal/exec', {
        method: 'POST',
        body: { cwd: state.terminalCwd, command: trimmed },
      });
      state.terminalCwd = res.cwd || state.terminalCwd;
      state.terminalHistory.push({ prompt, command: trimmed, output: res.output || '', isError: false });
    } catch (err) {
      state.terminalHistory.push({ prompt, command: trimmed, output: err.message || String(err), isError: true });
    } finally {
      state.terminalBusy = false;
      $('terminal-cwd').textContent = `uid=0 · cwd=${state.terminalCwd}`;
      renderTerminalHistory();
      renderDeviceState();
      $('terminal-input').focus();
    }
  }

  async function init() {
    // Tabs
    document.querySelectorAll('.tab-btn').forEach((btn) => {
      btn.addEventListener('click', () => {
        const target = btn.dataset.tab;
        document.querySelectorAll('.tab-btn').forEach((b) => {
          const active = b.dataset.tab === target;
          b.classList.toggle('active', active);
          b.setAttribute('aria-selected', String(active));
        });
        document.querySelectorAll('.tab-panel').forEach((p) => {
          p.classList.toggle('active', p.id === `tab-${target}`);
        });
        if (target === 'apps' && isRescueReady() && !state.installedAppsState) refreshInstalledApps();
        if (target === 'backup' && isRescueReady() && !state.backupCatalog) refreshBackupList();
        if (target === 'advanced' && isRescueReady() && state.explorerEntries.length === 0) refreshExplorer();
      });
    });

    // Sub-tabs
    document.querySelectorAll('[data-subtab]').forEach((btn) => {
      btn.addEventListener('click', () => {
        const sub = btn.dataset.subtab;
        document.querySelectorAll('[data-subtab]').forEach((b) => b.classList.toggle('active', b.dataset.subtab === sub));
        document.querySelectorAll('.subtab-panel').forEach((p) => p.classList.toggle('active', p.id === `subtab-${sub}`));
      });
    });

    $('modal-close').addEventListener('click', closeModal);
    $('modal-backdrop').addEventListener('click', (e) => {
      if (e.target === $('modal-backdrop')) closeModal();
    });

    const chipsEl = $('terminal-chips');
    for (const cmd of QUICK_COMMANDS) {
      const b = document.createElement('button');
      b.className = 'chip-btn mono';
      b.textContent = cmd;
      b.addEventListener('click', () => runTerminalCommand(cmd));
      chipsEl.appendChild(b);
    }

    try {
      const initData = await apiJson('/api/init');
      state.platform = initData.platform || 'windows';
      state.profiles = Array.isArray(initData.profiles) ? initData.profiles : [];
      state.blacklist = Array.isArray(initData.blacklist) ? initData.blacklist : [];
      renderProfiles();
    } catch (err) {
      showToast(`初始化失败: ${err.message}`);
    }

    $('btn-refresh-usb').addEventListener('click', () => pollStatus());
    $('btn-boot-start').addEventListener('click', startBoot);
    $('btn-reboot-normal-top').addEventListener('click', async () => {
      try {
        await apiJson('/api/rescue/action', { method: 'POST', body: { action: 'reboot', target: 'normal' } });
        appendLocalLog('[重启] 已发送安全重启回原系统指令');
        showToast('已发送重启回原系统指令，现在可拔下数据线');
        await pollStatus();
      } catch (err) {
        showToast(`重启失败: ${err.message}`);
      }
    });
    $('btn-copy-boot-log').addEventListener('click', () => copyText(state.bootLogs.join('\n'), '日志已复制'));
    $('btn-clear-boot-log').addEventListener('click', async () => {
      try {
        await apiJson('/api/rescue/action', { method: 'POST', body: { action: 'clear_logs', target: '' } });
      } catch {}
      state.bootLogs = [];
      renderBootLogs();
    });

    $('btn-slot-info').addEventListener('click', async () => {
      try {
        const res = await apiJson('/api/rescue/action', { method: 'POST', body: { action: 'slot_info', target: '' } });
        const info = res.output || '';
        const pre = document.createElement('pre');
        pre.className = 'log-box';
        pre.textContent = info.trim() || '(无输出)';
        const target = info.includes('active slot: a') ? 'b' : 'a';
        showModal({
          title: 'A/B 槽位信息',
          bodyEl: pre,
          buttons: [
            { label: '关闭', cls: 'btn-ghost', onClick: (c) => c() },
            {
              label: `切换到槽位 ${target.toUpperCase()}`,
              cls: 'btn-primary',
              onClick: async (close) => {
                close();
                try {
                  await apiJson('/api/rescue/action', { method: 'POST', body: { action: 'switch_slot', target } });
                  showToast(`已切换到槽位 ${target.toUpperCase()}`);
                } catch (err) {
                  showToast(`切换槽位失败: ${err.message}`);
                }
              },
            },
          ],
        });
      } catch (err) {
        showToast(`读取槽位失败: ${err.message}`);
      }
    });

    $('btn-remount-rw').addEventListener('click', async () => {
      try {
        await apiJson('/api/rescue/action', { method: 'POST', body: { action: 'remount', target: 'rw' } });
        showToast('已全部重新挂载为 RW');
        if (state.explorerEntries.length > 0) refreshExplorer();
      } catch (err) {
        showToast(`挂载 RW 失败: ${err.message}`);
      }
    });

    $('btn-remount-ro').addEventListener('click', async () => {
      try {
        await apiJson('/api/rescue/action', { method: 'POST', body: { action: 'remount', target: 'ro' } });
        showToast('已全部重新挂载为 RO');
        if (state.explorerEntries.length > 0) refreshExplorer();
      } catch (err) {
        showToast(`挂载 RO 失败: ${err.message}`);
      }
    });

    $('btn-open-win-mtp').addEventListener('click', async () => {
      try {
        await apiJson('/api/rescue/action', { method: 'POST', body: { action: 'open_explorer', target: '' } });
        showToast('已打开 Windows 文件资源管理器');
      } catch (err) {
        showToast(`打开失败: ${err.message}`);
      }
    });

    $('btn-reboot-menu').addEventListener('click', () => {
      const wrap = document.createElement('div');
      wrap.style.display = 'flex';
      wrap.style.flexDirection = 'column';
      wrap.style.gap = '8px';
      for (const [mode, label] of [
        ['normal', '正常系统 (normal)'],
        ['loader', 'Rockusb Loader (loader)'],
        ['recovery', 'Recovery (recovery)'],
        ['fastboot', 'Fastboot (fastboot)'],
      ]) {
        const b = document.createElement('button');
        b.className = `btn ${mode === 'normal' ? 'btn-primary' : 'btn-ghost'} btn-block`;
        b.textContent = label;
        b.addEventListener('click', async () => {
          closeModal();
          try {
            await apiJson('/api/rescue/action', { method: 'POST', body: { action: 'reboot', target: mode } });
            showToast(`已发送重启指令 (${mode})`);
            await pollStatus();
          } catch (err) {
            showToast(`重启失败: ${err.message}`);
          }
        });
        wrap.appendChild(b);
      }
      showModal({ title: '选择重启目标模式', bodyEl: wrap, buttons: [{ label: '取消', cls: 'btn-ghost', onClick: (c) => c() }] });
    });

    // Legal & open-source provenance modal
    if ($('btn-open-legal')) $('btn-open-legal').addEventListener('click', openLegalModal);
    if ($('btn-open-legal-top')) $('btn-open-legal-top').addEventListener('click', openLegalModal);

    // Apps
    $('btn-show-blacklist').addEventListener('click', openBlacklistModal);
    $('btn-refresh-apps').addEventListener('click', refreshInstalledApps);
    $('input-amr-files').addEventListener('change', (e) => {
      handleSelectedAmrFiles(e.target.files);
      e.target.value = '';
    });
    const dz = $('amr-dropzone');
    dz.addEventListener('dragover', (e) => {
      e.preventDefault();
      dz.classList.add('dragover');
    });
    dz.addEventListener('dragleave', () => dz.classList.remove('dragover'));
    dz.addEventListener('drop', (e) => {
      e.preventDefault();
      dz.classList.remove('dragover');
      if (e.dataTransfer && e.dataTransfer.files) handleSelectedAmrFiles(e.dataTransfer.files);
    });
    $('apps-search').addEventListener('input', (e) => {
      state.appsSearch = e.target.value;
      renderInstalledApps();
    });
    document.querySelectorAll('#apps-filters .filter-chip').forEach((btn) => {
      btn.addEventListener('click', () => {
        state.appsFilter = btn.dataset.filter;
        document.querySelectorAll('#apps-filters .filter-chip').forEach((b) => b.classList.toggle('active', b === btn));
        renderInstalledApps();
      });
    });

    // Backup
    $('btn-refresh-backup').addEventListener('click', refreshBackupList);
    $('btn-cancel-backup').addEventListener('click', () => {
      if (state.backupAbort) state.backupAbort.abort();
    });
    $('btn-backup-batch').addEventListener('click', runBatchExport);
    $('btn-copy-checksum').addEventListener('click', () => {
      if (state.lastChecksum && state.lastChecksum.sha256) copyText(state.lastChecksum.sha256, 'SHA-256 已复制');
    });

    // Explorer
    $('btn-explorer-up').addEventListener('click', () => {
      if (state.breadcrumbs.length > 1) {
        state.breadcrumbs.pop();
        refreshExplorer();
      }
    });
    $('btn-explorer-refresh').addEventListener('click', refreshExplorer);
    $('btn-explorer-mkdir').addEventListener('click', () => {
      const inp = document.createElement('input');
      inp.className = 'input';
      inp.placeholder = '输入新文件夹名称';
      showModal({
        title: '新建文件夹',
        bodyEl: inp,
        buttons: [
          { label: '取消', cls: 'btn-ghost', onClick: (c) => c() },
          {
            label: '创建',
            cls: 'btn-primary',
            onClick: async (close) => {
              close();
              try {
                const cur = state.breadcrumbs[state.breadcrumbs.length - 1];
                await apiJson('/api/explorer/mkdir', {
                  method: 'POST',
                  body: { dir: cur.remotePath, name: inp.value },
                });
                await refreshExplorer();
              } catch (err) {
                showToast(`创建文件夹失败: ${err.message}`);
              }
            },
          },
        ],
      });
    });
    $('input-explorer-upload').addEventListener('change', async (e) => {
      const file = e.target.files && e.target.files[0];
      e.target.value = '';
      if (!file) return;
      try {
        const cur = state.breadcrumbs[state.breadcrumbs.length - 1];
        await apiUploadBinary(
          `/api/explorer/upload?dir=${encodeURIComponent(cur.remotePath)}&name=${encodeURIComponent(file.name)}`,
          file
        );
        showToast(`已上传 ${file.name}`);
        await refreshExplorer();
      } catch (err) {
        showToast(`上传失败: ${err.message}`);
      }
    });

    // Terminal
    $('terminal-form').addEventListener('submit', (e) => {
      e.preventDefault();
      const val = $('terminal-input').value;
      $('terminal-input').value = '';
      runTerminalCommand(val);
    });
    $('terminal-input').addEventListener('keydown', (e) => {
      if (e.key === 'ArrowUp' && state.terminalCmdStack.length > 0) {
        e.preventDefault();
        state.terminalCmdIdx = Math.max(0, state.terminalCmdIdx - 1);
        $('terminal-input').value = state.terminalCmdStack[state.terminalCmdIdx] || '';
      } else if (e.key === 'ArrowDown' && state.terminalCmdStack.length > 0) {
        e.preventDefault();
        state.terminalCmdIdx = Math.min(state.terminalCmdStack.length, state.terminalCmdIdx + 1);
        $('terminal-input').value = state.terminalCmdStack[state.terminalCmdIdx] || '';
      }
    });
    $('btn-terminal-copy').addEventListener('click', () => {
      const dump = state.terminalHistory.map((h) => `${h.prompt} ${h.command}\n${h.output}`).join('\n\n');
      copyText(dump, '终端输出已复制');
    });
    $('btn-terminal-clear').addEventListener('click', () => {
      state.terminalHistory = [];
      renderTerminalHistory();
    });

    await pollStatus();
    setInterval(pollStatus, 1600);
  }

  init();
})();
