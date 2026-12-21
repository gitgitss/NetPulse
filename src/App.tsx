import { useCallback, useEffect, useState } from 'react';
import {
  cmd,
  isWeb,
  listenReleaseMemory,
  listenSettings,
  listenTick,
  listenUiVisibility,
  splitTotal,
  type MetaInfo,
  type Settings,
  type Snapshot,
  type SplitPoint,
} from './api';
import { fmtRate } from './format';
import { isUiHidden, setUiHidden } from './uiVisibility';
import Overview from './pages/Overview';
import Connections from './pages/Connections';
import History from './pages/History';
import SettingsPage from './pages/Settings';

type PageId = 'overview' | 'conns' | 'history' | 'settings';

const NAV: { id: PageId; label: string }[] = [
  { id: 'overview', label: '总览' },
  { id: 'conns', label: '连接' },
  { id: 'history', label: '历史' },
  { id: 'settings', label: '设置' },
];

function applyTheme(theme: string) {
  const el = document.documentElement;
  if (theme === 'light' || theme === 'dark') el.dataset.theme = theme;
  else delete el.dataset.theme;
}

function applyAccent(hex: string) {
  const m = /^#?([0-9a-f]{6})$/i.exec(hex || '');
  if (!m) return;
  const n = parseInt(m[1], 16);
  const r = (n >> 16) & 255;
  const g = (n >> 8) & 255;
  const b = n & 255;
  const el = document.documentElement;
  el.style.setProperty('--accent', `#${m[1]}`);
  el.style.setProperty('--accent-rgb', `${r}, ${g}, ${b}`);
  const lum = 0.299 * r + 0.587 * g + 0.114 * b;
  el.style.setProperty('--accent-fg', lum > 160 ? '#1b1b1f' : '#ffffff');
}

function Logo() {
  return (
    <>
      <svg className="logo-light" width="18" height="18" viewBox="0 0 24 24" fill="none" aria-hidden="true">
        <rect x="1" y="1" width="22" height="22" rx="6" fill="url(#np-lg-light)" />
        <path d="M4 13h3l2-5 3 9 2.6-7 1.6 3H20" stroke="#fff" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" fill="none" />
        <defs>
          <linearGradient id="np-lg-light" x1="0" y1="0" x2="24" y2="24" gradientUnits="userSpaceOnUse">
            <stop stopColor="#5b3df5" />
            <stop offset="1" stopColor="#2fb6c9" />
          </linearGradient>
        </defs>
      </svg>
      <svg className="logo-dark" width="18" height="18" viewBox="0 0 24 24" fill="none" aria-hidden="true">
        <rect x="1" y="1" width="22" height="22" rx="6" fill="url(#np-lg-dark)" />
        <path d="M4 13h3l2-5 3 9 2.6-7 1.6 3H20" stroke="url(#np-pulse-dark)" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" fill="none" />
        <defs>
          <linearGradient id="np-lg-dark" x1="0" y1="0" x2="24" y2="24" gradientUnits="userSpaceOnUse">
            <stop stopColor="#2d1a50" />
            <stop offset="1" stopColor="#100a1e" />
          </linearGradient>
          <linearGradient id="np-pulse-dark" x1="4" y1="8" x2="20" y2="16" gradientUnits="userSpaceOnUse">
            <stop stopColor="#b07dff" />
            <stop offset="0.55" stopColor="#7fc8ff" />
            <stop offset="1" stopColor="#5fe6ff" />
          </linearGradient>
        </defs>
      </svg>
    </>
  );
}

export default function App() {
  const [page, setPage] = useState<PageId>('overview');
  const [settings, setSettings] = useState<Settings | null>(null);
  const [meta, setMeta] = useState<MetaInfo | null>(null);
  const [snap, setSnap] = useState<Snapshot | null>(null);
  const [points, setPoints] = useState<SplitPoint[]>([]);
  const [elevErr, setElevErr] = useState<string | null>(null);

  useEffect(() => {
    let un: (() => void) | undefined;
    let unSettings: (() => void) | undefined;
    let disposed = false;
    (async () => {
      try {
        const [s, m, sn] = await Promise.all([cmd.getSettings(), cmd.getMeta(), cmd.getSnapshot()]);
        if (disposed) return;
        setSettings(s);
        setMeta(m);
        if (sn) setSnap(sn);
        applyTheme(s.theme);
        applyAccent(m.accent);
        document.documentElement.dataset.mica = m.mica ? '1' : '0';
        // 桌面端走 Tauri 事件；网页端走 HTTP 轮询，回调协议保持一致
        un = await listenTick((p) => {
          if (disposed || isUiHidden()) return;
          setSnap(p);
          setMeta((prev) => (prev ? { ...prev, etw_active: p.etw_active, etw_error: p.etw_error } : prev));
          setPoints((prev) => {
            const next = [...prev, { lan: p.rate.lan, wan: p.rate.wan }];
            if (next.length > 62) next.splice(0, next.length - 62);
            return next;
          });
        });
        // 网页配置台修改设置后，桌面端同步更新
        unSettings = await listenSettings((s2) => {
          if (disposed) return;
          setSettings(s2);
          applyTheme(s2.theme);
        });
      } catch (err) {
        console.error(err);
      }
    })();
    const onCtx = (e: MouseEvent) => {
      const t = e.target as HTMLElement | null;
      if (t && t.closest('input, textarea')) return;
      e.preventDefault();
    };
    document.addEventListener('contextmenu', onCtx);
    return () => {
      disposed = true;
      un?.();
      unSettings?.();
      document.removeEventListener('contextmenu', onCtx);
    };
  }, []);

  const loaded = settings !== null && meta !== null;
  useEffect(() => {
    if (!loaded) return;
    const id = requestAnimationFrame(() => {
      cmd.windowReady().catch(() => {});
    });
    return () => cancelAnimationFrame(id);
  }, [loaded]);

  // 后台轻量模式：主窗口隐藏 / 最小化时暂停界面更新与轮询，恢复时立即拉取最新快照；
  // 达到设定时长后后端会挂起 WebView2，这里同时清空图表历史数据。
  useEffect(() => {
    let disposed = false;
    let unVis: (() => void) | undefined;
    let unRel: (() => void) | undefined;
    let wasHidden = isUiHidden();
    const refresh = async () => {
      try {
        const s = await cmd.getSnapshot();
        if (disposed || !s) return;
        setSnap(s);
        setMeta((prev) => (prev ? { ...prev, etw_active: s.etw_active, etw_error: s.etw_error } : prev));
      } catch {
        // 忽略瞬时错误
      }
    };
    const onChange = (h: boolean) => {
      if (wasHidden === h) return;
      wasHidden = h;
      setUiHidden(h);
      if (!h) refresh();
    };
    if (!isWeb) {
      (async () => {
        try {
          const a = await listenUiVisibility((visible) => {
            if (!disposed) onChange(!visible);
          });
          if (disposed) {
            a();
            return;
          }
          unVis = a;
          const b = await listenReleaseMemory(() => {
            if (!disposed) setPoints([]);
          });
          if (disposed) b();
          else unRel = b;
        } catch {
          // 忽略事件订阅失败
        }
      })();
    }
    const onDocVis = () => {
      if (document.hidden) onChange(true);
      else onChange(false);
    };
    document.addEventListener('visibilitychange', onDocVis);
    if (document.hidden) onChange(true);
    return () => {
      disposed = true;
      document.removeEventListener('visibilitychange', onDocVis);
      unVis?.();
      unRel?.();
    };
  }, []);

  useEffect(() => {
    if (settings) applyTheme(settings.theme);
  }, [settings?.theme]);

  const handleApply = useCallback(async (next: Settings) => {
    const saved = await cmd.updateSettings(next);
    setSettings(saved);
    applyTheme(saved.theme);
    return saved;
  }, []);

  const handleAutostart = useCallback(async (enable: boolean) => {
    const saved = await cmd.setAutostart(enable);
    setSettings(saved);
    return saved;
  }, []);

  const handleElevate = useCallback(async () => {
    setElevErr(null);
    try {
      await cmd.elevate();
    } catch (e) {
      setElevErr(String(e));
      window.setTimeout(() => setElevErr(null), 6000);
    }
  }, []);

  const unitBinary = settings?.unit_binary ?? true;
  const totalRate = splitTotal(snap?.rate);

  return (
    <div className={`app ${isWeb ? 'web-mode' : ''}`}>
      <header
        className="titlebar"
        data-tauri-drag-region
        onDoubleClick={() => {
          if (!isWeb) cmd.winToggleMaximize().catch(() => {});
        }}
      >
        <div className="titlebar-left" data-tauri-drag-region>
          <Logo />
          <span className="titlebar-title" data-tauri-drag-region>
            NetPulse
          </span>
          {meta &&
            (meta.admin ? (
              <span className="chip chip-ok" title="以管理员身份运行，ETW 进程级流量采集可用">
                管理员 · ETW
              </span>
            ) : (
              <span className="chip chip-warn" title="未以管理员身份运行，仅采集网卡级数据">
                受限模式
              </span>
            ))}
        </div>
        <div className="titlebar-spacer" data-tauri-drag-region />
        <div className="titlebar-right">
          <span className="rate-mini" title="实时下载 / 上传（局域网 + 外网合计）">
            <span className="rx">↓ {fmtRate(totalRate.rx, unitBinary)}</span>
            <span className="tx">↑ {fmtRate(totalRate.tx, unitBinary)}</span>
          </span>
          <button className="winbtn" title="最小化" onClick={() => cmd.winMinimize()}>
            <span className="fluent">&#xE921;</span>
          </button>
          <button
            className="winbtn"
            title="最大化 / 还原"
            onClick={() => {
              cmd.winToggleMaximize().catch(() => {});
            }}
          >
            <span className="fluent">&#xE922;</span>
          </button>
          <button
            className="winbtn winbtn-close"
            title={
              settings?.close_to_tray
                ? settings.lightweight_mode
                  ? '关闭（轻量模式到托盘）'
                  : '关闭（最小化到托盘）'
                : '关闭'
            }
            onClick={() => {
              cmd.winClose().catch(() => {});
            }}
          >
            <span className="fluent">&#xE8BB;</span>
          </button>
        </div>
      </header>

      <nav className="tabs">
        {NAV.map((n) => (
          <button
            key={n.id}
            className={`tab ${page === n.id ? 'active' : ''}`}
            onClick={() => setPage(n.id)}
          >
            {n.label}
          </button>
        ))}
      </nav>

      {elevErr && <div className="notice notice-warn">{elevErr}</div>}

      <main className="content">
        {!loaded || !settings || !meta ? (
          <div className="center-hint">正在加载…</div>
        ) : page === 'overview' ? (
          <Overview snap={snap} settings={settings} meta={meta} points={points} onElevate={handleElevate} />
        ) : page === 'conns' ? (
          <Connections settings={settings} meta={meta} onElevate={handleElevate} />
        ) : page === 'history' ? (
          <History settings={settings} />
        ) : (
          <SettingsPage
            settings={settings}
            meta={meta}
            onApply={handleApply}
            onAutostart={handleAutostart}
            onElevate={handleElevate}
          />
        )}
      </main>
    </div>
  );
}