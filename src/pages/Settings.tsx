import { useCallback, useEffect, useRef, useState } from 'react';
import {
  cmd,
  isWeb,
  type ClashStatus,
  type GeoStatus,
  type MetaInfo,
  type Settings,
  type UpdateStatus,
  type WebConsoleStatus,
} from '../api';
import { fmtBytes, fmtRate } from '../format';
import { useUiHidden } from '../uiVisibility';

interface Props {
  settings: Settings;
  meta: MetaInfo;
  onApply: (next: Settings) => Promise<Settings>;
  onAutostart: (enable: boolean) => Promise<Settings>;
  onElevate: () => void;
}

function Toggle({
  checked,
  onChange,
  disabled,
}: {
  checked: boolean;
  onChange: (v: boolean) => void;
  disabled?: boolean;
}) {
  return (
    <label
      className={`toggle ${disabled ? 'disabled' : ''}`}
      onClick={(e) => {
        e.preventDefault();
        if (!disabled) onChange(!checked);
      }}
    >
      <input type="checkbox" checked={checked} disabled={disabled} readOnly />
      <span className="track">
        <span className="thumb" />
      </span>
    </label>
  );
}

function parseExcluded(text: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of text.split(/\r?\n|,|;/)) {
    const s = raw.trim().replace(/\.exe$/i, '');
    if (!s) continue;
    const k = s.toLowerCase();
    if (seen.has(k)) continue;
    seen.add(k);
    out.push(s);
  }
  return out;
}

function parseLanRules(text: string): string[] {
  const seen = new Set<string>();
  const out: string[] = [];
  for (const raw of text.split(/\r?\n|,|;/)) {
    const s = raw.trim();
    if (!s) continue;
    const k = s.toLowerCase();
    if (seen.has(k)) continue;
    seen.add(k);
    out.push(s);
  }
  return out;
}

export default function SettingsPage({ settings, meta, onApply, onAutostart, onElevate }: Props) {
  const [excludedText, setExcludedText] = useState(settings.excluded_processes.join('\n'));
  const [lanRulesText, setLanRulesText] = useState((settings.lan_rules ?? []).join('\n'));
  const [retentionText, setRetentionText] = useState(String(settings.retention_days));
  const [webPortText, setWebPortText] = useState(String(settings.web_console_port ?? 17890));
  const [webTokenText, setWebTokenText] = useState(settings.web_console_token ?? '');
  const [webStatus, setWebStatus] = useState<WebConsoleStatus | null>(null);
  const [fwBusy, setFwBusy] = useState(false);
  const [fwMsg, setFwMsg] = useState<string | null>(null);
  const [copyMsg, setCopyMsg] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [savedAt, setSavedAt] = useState(0);
  const [err, setErr] = useState<string | null>(null);
  const [autoBusy, setAutoBusy] = useState(false);

  const [geo, setGeo] = useState<GeoStatus | null>(null);
  const [geoBusy, setGeoBusy] = useState(false);
  const [geoMsg, setGeoMsg] = useState<string | null>(null);
  const [clashStatus, setClashStatus] = useState<ClashStatus | null>(null);
  const [updateAccelText, setUpdateAccelText] = useState(settings.update_accelerator ?? '');
  const [upd, setUpd] = useState<UpdateStatus | null>(null);
  const [updBusy, setUpdBusy] = useState<'' | 'check' | 'download' | 'install'>('');
  const [updMsg, setUpdMsg] = useState<string | null>(null);
  const updAutoCheckedRef = useRef(false);
  const versionAtMountRef = useRef(meta.version);
  const uiHidden = useUiHidden();

  // 保存序列号：只让最后一次保存的结果生效，避免快速连续点击时旧响应覆盖新状态
  const seqRef = useRef(0);
  const latestRef = useRef(settings);
  const settingsRef = useRef(settings);
  settingsRef.current = settings;

  const apply = useCallback(
    (patchObj: Partial<Settings>) => {
      const next: Settings = { ...latestRef.current, ...patchObj };
      latestRef.current = next;
      const seq = ++seqRef.current;
      setSaving(true);
      setErr(null);
      onApply(next)
        .then((saved) => {
          if (seq === seqRef.current) {
            latestRef.current = saved;
            setSaving(false);
            setSavedAt(Date.now());
          }
        })
        .catch((e) => {
          if (seq === seqRef.current) {
            latestRef.current = settingsRef.current;
            setSaving(false);
            setErr(String(e));
          }
        });
    },
    [onApply],
  );

  // 外部（如开机自启）同步回来的设置值
  useEffect(() => {
    if (!saving) latestRef.current = settings;
  }, [settings, saving]);

  useEffect(() => {
    if (!savedAt) return;
    const id = window.setTimeout(() => setSavedAt(0), 2500);
    return () => window.clearTimeout(id);
  }, [savedAt]);

  useEffect(() => {
    setRetentionText(String(settings.retention_days));
  }, [settings.retention_days]);

  useEffect(() => {
    setWebPortText(String(settings.web_console_port ?? 17890));
  }, [settings.web_console_port]);

  useEffect(() => {
    setWebTokenText(settings.web_console_token ?? '');
  }, [settings.web_console_token]);

  useEffect(() => {
    setUpdateAccelText(settings.update_accelerator ?? '');
  }, [settings.update_accelerator]);

  const excludedKey = (settings.excluded_processes ?? []).join('\n');
  useEffect(() => {
    setExcludedText(excludedKey);
  }, [excludedKey]);

  const lanRulesKey = (settings.lan_rules ?? []).join('\n');
  useEffect(() => {
    setLanRulesText(lanRulesKey);
  }, [lanRulesKey]);

  // 网页配置服务运行状态轮询（窗口隐藏到后台时暂停）
  useEffect(() => {
    if (uiHidden) return;
    let alive = true;
    const load = () => {
      cmd
        .getWebConsoleStatus()
        .then((s) => {
          if (alive) setWebStatus(s);
        })
        .catch(() => {});
    };
    load();
    const id = window.setInterval(load, 1500);
    return () => {
      alive = false;
      window.clearInterval(id);
    };
  }, [uiHidden]);

  // 网页配置端口：输入停止 0.6 秒后自动保存（1024–65535 的合法整数）
  useEffect(() => {
    const n = Number(webPortText);
    if (!Number.isInteger(n) || n < 1024 || n > 65535) return;
    if (n === latestRef.current.web_console_port) return;
    const id = window.setTimeout(() => apply({ web_console_port: n }), 600);
    return () => window.clearTimeout(id);
  }, [webPortText, apply]);

  // 网页配置访问密钥：输入停止 0.6 秒后自动保存（trim 后对比）
  useEffect(() => {
    const t = webTokenText.trim();
    if (t === (latestRef.current.web_console_token ?? '')) return;
    const id = window.setTimeout(() => apply({ web_console_token: t }), 600);
    return () => window.clearTimeout(id);
  }, [webTokenText, apply]);

  // 更新加速地址：输入停止 0.6 秒后自动保存
  useEffect(() => {
    const t = updateAccelText.trim();
    if (t === (latestRef.current.update_accelerator ?? '')) return;
    const id = window.setTimeout(() => apply({ update_accelerator: t }), 600);
    return () => window.clearTimeout(id);
  }, [updateAccelText, apply]);

  useEffect(() => {
    cmd.geoipStatus()
      .then(setGeo)
      .catch(() => {});
  }, []);

  // 插件状态（Clash 控制 API 连接情况；窗口隐藏到后台时暂停轮询）
  useEffect(() => {
    if (uiHidden) return;
    let alive = true;
    const load = () => {
      cmd
        .getClashStatus()
        .then((s) => {
          if (alive) setClashStatus(s);
        })
        .catch(() => {});
    };
    load();
    const id = window.setInterval(load, 2000);
    return () => {
      alive = false;
      window.clearInterval(id);
    };
  }, [uiHidden]);

  // 更新状态轮询；首次进入设置页时若尚未检查过，自动检查一次（窗口隐藏到后台时暂停）
  useEffect(() => {
    if (uiHidden) return;
    let alive = true;
    let timer = 0;
    const load = async () => {
      try {
        const s = await cmd.updateStatus();
        if (!alive) return;
        setUpd(s);
        if (!updAutoCheckedRef.current && s.phase === 'idle') {
          updAutoCheckedRef.current = true;
          try {
            const ns = await cmd.updateCheck();
            if (!alive) return;
            setUpd(ns);
            if (ns.phase === 'error') setUpdMsg(ns.error || '检查更新失败');
          } catch (e) {
            if (alive) setUpdMsg(String(e));
          }
        }
      } catch {
        // 忽略瞬时错误
      }
      if (alive) timer = window.setTimeout(load, 700);
    };
    load();
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
  }, [uiHidden]);

  // 保留天数：输入停止 0.5 秒后自动保存（仅在 7–3650 的合法整数时）
  useEffect(() => {
    const n = Number(retentionText);
    if (!Number.isInteger(n) || n < 7 || n > 3650) return;
    if (n === latestRef.current.retention_days) return;
    const id = window.setTimeout(() => apply({ retention_days: n }), 500);
    return () => window.clearTimeout(id);
  }, [retentionText, apply]);

  // 不统计的进程：输入停止 0.6 秒后自动保存
  useEffect(() => {
    const list = parseExcluded(excludedText);
    if (JSON.stringify(list) === JSON.stringify(latestRef.current.excluded_processes)) return;
    const id = window.setTimeout(() => apply({ excluded_processes: list }), 600);
    return () => window.clearTimeout(id);
  }, [excludedText, apply]);

  // 自定义局域网规则：输入停止 0.6 秒后自动保存
  useEffect(() => {
    const list = parseLanRules(lanRulesText);
    if (JSON.stringify(list) === JSON.stringify(latestRef.current.lan_rules ?? [])) return;
    const id = window.setTimeout(() => apply({ lan_rules: list }), 600);
    return () => window.clearTimeout(id);
  }, [lanRulesText, apply]);

  const toggleAutostart = async (enable: boolean) => {
    setAutoBusy(true);
    setErr(null);
    try {
      const saved = await onAutostart(enable);
      latestRef.current = saved;
    } catch (e) {
      setErr(String(e));
    } finally {
      setAutoBusy(false);
    }
  };

  const downloadGeo = async () => {
    setGeoBusy(true);
    setGeoMsg(null);
    try {
      const g = await cmd.downloadGeoip();
      setGeo(g);
      setGeoMsg('下载完成，已重新加载生效');
    } catch (e) {
      setGeoMsg(String(e));
    } finally {
      setGeoBusy(false);
    }
  };

  const checkUpdate = async () => {
    setUpdBusy('check');
    setUpdMsg(null);
    try {
      const s = await cmd.updateCheck();
      setUpd(s);
      if (s.phase === 'up_to_date') setUpdMsg(`当前已是最新版本 v${s.current_version}`);
      else if (s.has_update) setUpdMsg(`发现新版本 v${s.latest_version}`);
    } catch (e) {
      setUpdMsg(String(e));
    } finally {
      setUpdBusy('');
    }
  };

  const downloadUpdate = async () => {
    setUpdBusy('download');
    setUpdMsg(null);
    try {
      const s = await cmd.updateDownload();
      setUpd(s);
    } catch (e) {
      setUpdMsg(String(e));
    } finally {
      setUpdBusy('');
    }
  };

  const installUpdate = async () => {
    if (!window.confirm('将退出 NetPulse，完成更新后自动重新启动。现在安装吗？')) return;
    setUpdBusy('install');
    setUpdMsg('正在安装并重启…');
    try {
      await cmd.updateInstall();
    } catch {
      // 进程退出时连接可能中断，继续轮询重启后的版本
    }
    setUpd((prev) => (prev ? { ...prev, phase: 'installing' } : prev));
    const started = Date.now();
    const poll = async () => {
      if (Date.now() - started > 90000) {
        setUpdBusy('');
        setUpdMsg('未检测到新版本启动，请手动启动 NetPulse');
        return;
      }
      try {
        const m = await cmd.getMeta();
        if (m.version !== versionAtMountRef.current) {
          window.location.reload();
          return;
        }
      } catch {
        // 更新重启期间服务短暂不可用
      }
      window.setTimeout(poll, 1200);
    };
    window.setTimeout(poll, 2500);
  };

  const toggleClashPlugin = (enable: boolean) => {
    const set = new Set(latestRef.current.plugins ?? []);
    if (enable) set.add('mihomo-source');
    else set.delete('mihomo-source');
    apply({ plugins: Array.from(set) });
  };
  const clashInstalled = (settings.plugins ?? []).includes('mihomo-source');

  const allowWebFirewall = async () => {
    setFwBusy(true);
    setFwMsg(null);
    try {
      const msg = await cmd.webConsoleFirewall();
      setFwMsg(msg);
    } catch (e) {
      setFwMsg(String(e));
    } finally {
      setFwBusy(false);
    }
  };

  const copyWebUrl = async (target?: string) => {
    const urls = webStatus?.urls ?? [];
    const preferred = urls.find((u) => !/^https?:\/\/(127\.0\.0\.1|localhost)(:|\/)/i.test(u)) ?? urls[0];
    const text = target ?? preferred;
    if (!text) return;
    let ok = false;
    try {
      await navigator.clipboard.writeText(text);
      ok = true;
    } catch {
      try {
        const ta = document.createElement('textarea');
        ta.value = text;
        ta.style.position = 'fixed';
        ta.style.opacity = '0';
        document.body.appendChild(ta);
        ta.select();
        ok = document.execCommand('copy');
        document.body.removeChild(ta);
      } catch {
        ok = false;
      }
    }
    setCopyMsg(ok ? `已复制：${text}` : '复制失败，请手动选择地址复制');
    window.setTimeout(() => setCopyMsg(null), 3000);
  };

  const restartApp = async () => {
    if (!window.confirm('将重启 NetPulse，使硬件加速 / 渲染 GPU 设置生效。现在重启吗？')) return;
    setErr(null);
    try {
      await cmd.restartApp();
    } catch (e) {
      setErr(String(e));
    }
  };

  const gpuOptionLabel = (v: string) =>
    v === 'low' ? '低功耗 GPU' : v === 'high' ? '高性能 GPU' : '自动选择';
  const renderDirty =
    settings.hw_accel !== meta.effective_hw_accel ||
    settings.render_gpu !== (meta.effective_render_gpu || 'auto');

  const webUrls = webStatus?.urls ?? [];
  const hasLanUrl = webUrls.some((u) => !/^https?:\/\/(127\.0\.0\.1|localhost)(:|\/)/i.test(u));
  const webPortNum = Number(webPortText);
  const webPortDirty =
    !Number.isInteger(webPortNum) ||
    webPortNum < 1024 ||
    webPortNum > 65535 ||
    webPortNum !== settings.web_console_port;

  const updPhase = upd?.phase ?? 'idle';
  const updPct = Math.max(0, Math.min(100, Number(upd?.percent) || 0));
  const updHasUpdate = !!upd?.has_update;
  const updErrorText = updMsg || upd?.error || null;

  return (
    <div className="page page-scroll">
      <div className="settings-wrap">
        <section className="card set-card">
          <h2>常规</h2>
          <div className="set-row">
            <div>
              <div className="set-label">刷新间隔</div>
              <div className="set-desc">界面与实时速率的刷新频率（底层每 0.5 秒采样一次，历史聚合按 5 秒写入，不受此项影响）</div>
            </div>
            <div className="seg">
              {[
                [500, '0.5 秒'],
                [1000, '1 秒'],
                [2000, '2 秒'],
                [5000, '5 秒'],
              ].map(([v, l]) => (
                <button
                  key={v}
                  className={settings.refresh_ms === v ? 'on' : ''}
                  onClick={() => apply({ refresh_ms: v as number })}
                >
                  {l}
                </button>
              ))}
            </div>
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">连接页刷新间隔</div>
              <div className="set-desc">连接明细表的自动刷新频率，仅连接页生效；每次请求完成后才计时下一次，大连接表时不会堆积请求</div>
            </div>
            <div className="seg">
              {[
                [1000, '1 秒'],
                [2000, '2 秒'],
                [5000, '5 秒'],
                [10000, '10 秒'],
                [30000, '30 秒'],
              ].map(([v, l]) => (
                <button
                  key={v}
                  className={settings.connections_refresh_ms === v ? 'on' : ''}
                  onClick={() => apply({ connections_refresh_ms: v as number })}
                >
                  {l}
                </button>
              ))}
            </div>
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">主题</div>
              <div className="set-desc">跟随系统时使用 Windows 的浅色 / 深色模式</div>
            </div>
            <div className="seg">
              {[
                ['system', '跟随系统'],
                ['light', '浅色'],
                ['dark', '深色'],
              ].map(([v, l]) => (
                <button key={v} className={settings.theme === v ? 'on' : ''} onClick={() => apply({ theme: v })}>
                  {l}
                </button>
              ))}
            </div>
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">关闭主窗口时最小化到托盘</div>
              <div className="set-desc">关闭后程序仍在托盘运行并持续统计；从托盘菜单「退出 NetPulse」才会真正退出</div>
            </div>
            <Toggle checked={settings.close_to_tray} onChange={(v) => apply({ close_to_tray: v })} />
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">轻量模式</div>
              <div className="set-desc">
                开启后，关闭主窗口到托盘时会关闭并销毁界面（退出 WebView2 渲染进程，仅保留托盘、后台流量采集与网页配置服务），可显著降低托盘常驻内存；从托盘重新打开时自动重建窗口。关闭后仅隐藏窗口。需先开启「关闭主窗口时最小化到托盘」。
              </div>
            </div>
            <Toggle
              checked={settings.lightweight_mode}
              disabled={!settings.close_to_tray}
              onChange={(v) => apply({ lightweight_mode: v })}
            />
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">开机自启</div>
              <div className="set-desc">通过 Windows 计划任务实现（登录时触发、最高权限），开机后自动以管理员身份静默启动</div>
            </div>
            <Toggle checked={settings.autostart} disabled={autoBusy} onChange={toggleAutostart} />
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">流量单位：1024 进制</div>
              <div className="set-desc">开启时 1 KB = 1024 B；关闭后使用 1000 进制（部分网卡驱动、运营商按十进制标注）</div>
            </div>
            <Toggle checked={settings.unit_binary} onChange={(v) => apply({ unit_binary: v })} />
          </div>
        </section>

        <section className="card set-card">
          <h2>渲染与性能</h2>
          {renderDirty && (
            <div className="set-row render-restart-row">
              <div>
                <div className="set-label">
                  渲染设置已修改 <span className="pill pill-warn">重启后生效</span>
                </div>
                <div className="set-desc">
                  当前运行的仍是启动时的配置：{meta.effective_hw_accel ? '硬件加速开' : '硬件加速关'} ·{' '}
                  {gpuOptionLabel(meta.effective_render_gpu || 'auto')}。
                </div>
              </div>
              {isWeb ? (
                <span className="muted small">请在运行主机的桌面端设置中重启</span>
              ) : (
                <button className="btn btn-primary" onClick={restartApp}>
                  立即重启
                </button>
              )}
            </div>
          )}
          <div className="set-row">
            <div>
              <div className="set-label">硬件加速</div>
              <div className="set-desc">
                使用 WebView2 GPU 渲染界面；关闭后改用 CPU 软件渲染，可降低 GPU / 显存占用，但 CPU 占用会上升，动画流畅度可能下降。修改后需重启 NetPulse 生效。
              </div>
            </div>
            <Toggle checked={settings.hw_accel} onChange={(v) => apply({ hw_accel: v })} />
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">渲染 GPU</div>
              <div className="set-desc">
                仅在开启硬件加速时生效，重启后生效。低功耗优先使用核显，高性能优先使用独显；实际选择仍取决于系统显卡驱动与可用 GPU。
                {meta.gpus && meta.gpus.length > 0
                  ? ` 检测到：${meta.gpus.join(' / ')}`
                  : ' 未检测到可用显卡信息。'}
              </div>
            </div>
            <div className="seg">
              {[
                ['auto', '自动'],
                ['low', '低功耗'],
                ['high', '高性能'],
              ].map(([v, l]) => (
                <button
                  key={v}
                  disabled={!settings.hw_accel}
                  className={settings.render_gpu === v ? 'on' : ''}
                  title={
                    v === 'low'
                      ? '核显 / 低功耗 GPU 优先'
                      : v === 'high'
                        ? '独显 / 高性能 GPU 优先'
                        : '跟随系统默认选择'
                  }
                  onClick={() => apply({ render_gpu: v })}
                >
                  {l}
                </button>
              ))}
            </div>
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">最小化 / 隐藏时的刷新间隔</div>
              <div className="set-desc">
                窗口最小化或隐藏到托盘后降低界面刷新频率，减少 WebView2 的 IPC、重绘与内存写入；后台统计、托盘提示和网页配置端口仍按正常频率工作。
              </div>
            </div>
            <div className="seg">
              {[
                [1000, '1 秒'],
                [2000, '2 秒'],
                [5000, '5 秒'],
                [10000, '10 秒'],
                [30000, '30 秒'],
              ].map(([v, l]) => (
                <button
                  key={v}
                  className={settings.background_refresh_ms === v ? 'on' : ''}
                  onClick={() => apply({ background_refresh_ms: v as number })}
                >
                  {l}
                </button>
              ))}
            </div>
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">隐藏时释放内存</div>
              <div className="set-desc">
                窗口最小化或隐藏到托盘达到设定时长后，暂停 WebView2 渲染进程并清空界面图表缓存，降低后台内存占用；再次打开窗口时自动恢复，图表会重新积累。选择「不释放」则只降低刷新频率。
              </div>
            </div>
            <div className="seg">
              {[
                [0, '不释放'],
                [1, '1 分钟'],
                [5, '5 分钟'],
                [10, '10 分钟'],
                [30, '30 分钟'],
              ].map(([v, l]) => (
                <button
                  key={v}
                  className={settings.release_memory_minutes === v ? 'on' : ''}
                  onClick={() => apply({ release_memory_minutes: v as number })}
                >
                  {l}
                </button>
              ))}
            </div>
          </div>
        </section>

        <section className="card set-card">
          <h2>网页配置端口</h2>
          <div className="set-row">
            <div>
              <div className="set-label">
                启用网页配置服务{' '}
                <span
                  className={`pill ${
                    webStatus?.running ? 'pill-ok' : settings.web_console_enabled ? 'pill-warn' : ''
                  }`}
                >
                  {webStatus?.running ? '运行中' : settings.web_console_enabled ? '未运行' : '未启用'}
                </span>
              </div>
              <div className="set-desc">
                在 NetPulse 后台进程内开启网页访问端口：不用打开桌面主窗口，用浏览器即可使用与桌面端完全一致的全部界面与功能（总览、连接、历史、设置）。服务随主程序运行（托盘常驻即可），完全退出主程序后停止。
              </div>
            </div>
            <Toggle
              checked={settings.web_console_enabled}
              onChange={(v) => apply({ web_console_enabled: v })}
            />
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">服务状态</div>
              <div className="set-desc">
                {webStatus
                  ? webStatus.running
                    ? `监听端口 ${webStatus.port} · ${
                        webStatus.lan ? '允许局域网访问（0.0.0.0）' : '仅本机 127.0.0.1'
                      }${webStatus.token_set ? ' · 已设置访问密钥' : ' · 未设置访问密钥'}`
                    : webStatus.error
                      ? `未运行：${webStatus.error}`
                      : '已启用但尚未启动'
                  : '获取状态中…'}
              </div>
              {webStatus && webStatus.urls.length > 0 && (
                <div className="url-list">
                  {webStatus.urls.map((u) => (
                    <div key={u} className="url-item">
                      <span className="mono set-path">{u}</span>
                      <button className="btn btn-mini" onClick={() => copyWebUrl(u)}>
                        复制
                      </button>
                    </div>
                  ))}
                </div>
              )}
              {copyMsg && <div className="set-msg">{copyMsg}</div>}
            </div>
            <button
              className="btn"
              disabled={!webStatus || webStatus.urls.length === 0}
              onClick={() => copyWebUrl()}
            >
              {hasLanUrl ? '复制局域网地址' : '复制地址'}
            </button>
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">监听端口</div>
              <div className="set-desc">
                1024–65535，默认 17890。修改后保存即自动重启监听；如果通过网页本身修改端口，页面会断开，需要用新地址重新打开。
              </div>
            </div>
            <div className="inline-field">
              <input
                type="number"
                className="input num-input"
                min={1024}
                max={65535}
                value={webPortText}
                onChange={(e) => setWebPortText(e.target.value)}
                onBlur={() => {
                  const n = Number(webPortText);
                  if (!Number.isInteger(n) || n < 1024 || n > 65535) {
                    setWebPortText(String(latestRef.current.web_console_port ?? 17890));
                  }
                }}
              />
            </div>
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">允许局域网访问</div>
              <div className="set-desc">
                开启时监听 0.0.0.0，同一局域网的其他设备可通过本机 IP 访问；关闭时仅本机 127.0.0.1 可访问。切换后监听会立即重建。
              </div>
            </div>
            <Toggle
              checked={settings.web_console_lan}
              onChange={(v) => apply({ web_console_lan: v })}
            />
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">访问密钥</div>
              <div className="set-desc">
                留空表示不校验；设置后打开网页或其他设备访问时需要输入该密钥（也可在链接后加 ?key=密钥）。只保护 /api 接口，修改后自动保存并立即生效。
              </div>
            </div>
            <input
              type="text"
              className="input text-input"
              placeholder="留空则不校验"
              autoComplete="off"
              spellCheck={false}
              value={webTokenText}
              onChange={(e) => setWebTokenText(e.target.value)}
            />
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">Windows 防火墙放行</div>
              <div className="set-desc">
                如果要从局域网其他设备访问，需要放行当前端口的 TCP 入站规则（规则名：NetPulse Web Config）。
                {!meta.admin && ' 当前为受限模式，需要管理员身份运行后才能添加防火墙规则。'}
              </div>
              {fwMsg && <div className="set-msg">{fwMsg}</div>}
            </div>
            <button
              className="btn"
              disabled={fwBusy || !settings.web_console_enabled || webPortDirty}
              onClick={allowWebFirewall}
            >
              {fwBusy ? '正在放行…' : '放行当前端口'}
            </button>
          </div>
        </section>

        <section className="card set-card">
          <h2>历史数据</h2>
          <div className="set-row">
            <div>
              <div className="set-label">保留天数</div>
              <div className="set-desc">超过天数的历史小时桶会在后台自动删除（7–3650 天）</div>
            </div>
            <div className="inline-field">
              <input
                type="number"
                className="input num-input"
                min={7}
                max={3650}
                value={retentionText}
                onChange={(e) => setRetentionText(e.target.value)}
                onBlur={() => {
                  const n = Number(retentionText);
                  if (!Number.isInteger(n) || n < 7 || n > 3650) {
                    setRetentionText(String(latestRef.current.retention_days));
                  }
                }}
              />
              <span className="muted">天</span>
            </div>
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">数据目录</div>
              <div className="mono set-path">{meta.data_dir}</div>
              <div className="set-desc">
                traffic.db（SQLite，小时聚合表）、settings.json、geoip/（GeoLite2 数据库）
                {isWeb && '；网页端无法直接打开运行主机上的目录，请在桌面端点击「打开目录」'}
              </div>
            </div>
            <button
              className="btn"
              disabled={isWeb}
              title={isWeb ? '网页端无法打开运行主机上的目录' : '打开数据目录'}
              onClick={() => cmd.openDataDir().catch(() => {})}
            >
              打开目录
            </button>
          </div>
        </section>

        <section className="card set-card">
          <h2>插件</h2>
          <div className="set-row">
            <div>
              <div className="set-label">
                Mihomo / Clash 目标归因（可选）{' '}
                <span className={`pill ${clashInstalled ? (clashStatus?.connected ? 'pill-ok' : 'pill-warn') : ''}`}>
                  {clashInstalled ? (clashStatus?.connected ? '已安装 · 已连接' : '已安装 · 等待 Clash') : '未安装'}
                </span>
              </div>
              <div className="set-desc">
                按来源拆分 mihomo（mihomo-本机、mihomo-局域网IP）已内置，无需安装插件即可在总览进程排行、历史「按进程」和连接页看到。仅在需要进一步知道「每个客户端具体访问了哪些远程 IP / 域名」时再安装本插件：通过 Clash 控制 API 读取 /connections 的 sourceIP 与目标元数据，为历史页点击 mihomo-* 行提供逐目标流量排行，并用 API 来源比例校正外网拆分。自动发现 Clash
                Verge 的命名管道或本地 external-controller，无需手动填写密钥；勾选即安装并立即生效，关闭即卸载。插件只对安装后的新流量生效，旧历史无法反推。
              </div>
              {clashInstalled && (
                <div className="set-desc mono">
                  状态：{clashStatus?.connected ? `已连接 ${clashStatus.endpoint}` : '未检测到 Clash 控制 API'}
                  {' · '}活跃连接 {clashStatus?.active_connections ?? 0}
                  {' · '}监听端口 {(clashStatus?.listen_ports ?? []).slice(0, 6).join(', ') || '—'}
                </div>
              )}
            </div>
            <Toggle checked={clashInstalled} onChange={toggleClashPlugin} />
          </div>
        </section>

        <section className="card set-card">
          <h2>增强功能</h2>
          <div className="set-row">
            <div>
              <div className="set-label">远程 IP 归属地（GeoIP）</div>
              <div className="set-desc">读取本地 GeoLite2 数据库，显示国家 / 省市与运营商（ASN）；查询完全在本机完成</div>
            </div>
            <Toggle checked={settings.geoip_enabled} onChange={(v) => apply({ geoip_enabled: v })} />
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">数据库状态</div>
              <div className="set-desc">
                GeoLite2-City：{geo ? (geo.city ? '已就绪' : '未下载') : '检测中…'} · GeoLite2-ASN：
                {geo ? (geo.asn ? '已就绪' : '未下载') : '检测中…'}
                {geo && <span className="mono">（{geo.dir}）</span>}
              </div>
              {geoMsg && <div className="set-msg">{geoMsg}</div>}
            </div>
            <button className="btn" disabled={geoBusy} onClick={downloadGeo}>
              {geoBusy ? '下载中…（约 70 MB）' : geo ? '下载 / 更新数据库' : '下载数据库'}
            </button>
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">远程域名反向解析（PTR）</div>
              <div className="set-desc">对公网 IP 异步反查域名，显示在连接明细和远程 IP 列表；内网地址不解析，结果缓存 10 分钟</div>
            </div>
            <Toggle checked={settings.dns_resolve} onChange={(v) => apply({ dns_resolve: v })} />
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">托盘悬停提示显示实时速率</div>
              <div className="set-desc">托盘图标提示中显示「↓ 下载 · ↑ 上传」（局域网 + 外网合计）</div>
            </div>
            <Toggle checked={settings.tray_tooltip} onChange={(v) => apply({ tray_tooltip: v })} />
          </div>
        </section>

        <section className="card set-card">
          <h2>局域网规则</h2>
          <div className="set-col">
            <div className="set-label">局域网:端口</div>
            <textarea
              className="input textarea mono"
              rows={5}
              placeholder={'每行一个规则，例如：\n192.168.1.10:445\n100.64.1.2:8080\n*:5353\n203.0.113.8'}
              spellCheck={false}
              value={lanRulesText}
              onChange={(e) => setLanRulesText(e.target.value)}
            />
            <div className="set-desc">
              每行一个规则，命中后该远端端点按局域网统计（显示在局域网栏）：支持 IP:端口（IPv6 写成 [地址]:端口）、单个 IP，或只写端口（8080 / *:8080 表示所有远端该端口）。换行、逗号或分号分隔均可；忽略大小写；停止输入后自动保存，立即影响实时速率、连接页的局域网标记、进程 / 网卡 / Wi-Fi / 远程 IP 排行，以及此后写入的历史流量。规则调整不会回溯重算此前已经按旧口径落盘的历史数据。
            </div>
          </div>
        </section>

        <section className="card set-card">
          <h2>进程过滤</h2>
          <div className="set-col">
            <div className="set-label">不统计的进程</div>
            <textarea
              className="input textarea mono"
              rows={4}
              placeholder={'每行一个进程名，例如：\nchrome.exe\nTelegram.exe'}
              spellCheck={false}
              value={excludedText}
              onChange={(e) => setExcludedText(e.target.value)}
            />
            <div className="set-desc">
              这些进程不会出现在进程列表、进程排行与「按进程」历史统计中（仍计入全局与网卡流量）。只写进程名，不含路径；忽略大小写；可用换行或逗号分隔；停止输入后自动保存。
            </div>
          </div>
        </section>

        <section className="card set-card">
          <h2>运行状态</h2>
          <div className="set-row">
            <div>
              <div className="set-label">当前权限</div>
              <div className="set-desc">
                {meta.admin ? '管理员 — 可启用 ETW 进程级流量采集' : '标准用户（受限模式）— 仅采集网卡级速率与流量，进程 / 连接速率 / 远程 IP 不可用'}
              </div>
            </div>
            {!meta.admin && (
              <button className="btn btn-primary" onClick={onElevate}>
                以管理员身份重启
              </button>
            )}
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">ETW 流量采集</div>
              <div className="set-desc">
                {meta.etw_active ? '运行中（Microsoft-Windows-Kernel-Network，实时事件）' : `未启用${meta.etw_error ? '：' + meta.etw_error : ''}`}
              </div>
            </div>
            <span className={`pill ${meta.etw_active ? 'pill-ok' : 'pill-warn'}`}>{meta.etw_active ? '采集中' : '未启用'}</span>
          </div>
          <div className="set-desc">
            数据来源：GetIfTable2（网卡计数 / 链路速率）、WMI 无线接口 API（当前 Wi-Fi）、GetExtendedTcpTable / UdpTable（连接表）、ETW Kernel-Network（进程与每流字节数）。本机回环（127.0.0.1）不计入；局域网 / 外网按远端地址划分。
          </div>
        </section>

        <section className="card set-card">
          <h2>软件更新</h2>
          <div className="set-row">
            <div>
              <div className="set-label">
                当前版本 v{meta.version}{' '}
                {updPhase === 'checking' && <span className="pill">检查中</span>}
                {updPhase === 'available' && upd?.latest_version && (
                  <span className="pill pill-ok">发现新版本 v{upd.latest_version}</span>
                )}
                {updPhase === 'up_to_date' && <span className="pill pill-ok">已是最新</span>}
                {updPhase === 'downloading' && (
                  <span className="pill pill-warn">下载中 {updPct.toFixed(0)}%</span>
                )}
                {updPhase === 'ready' && <span className="pill pill-ok">已下载，待安装</span>}
                {updPhase === 'installing' && <span className="pill pill-warn">安装中</span>}
                {updPhase === 'error' && <span className="pill pill-warn">更新失败</span>}
              </div>
              <div className="set-desc">
                应用内检查 GitHub 最新 Release 并下载更新：优先使用下方加速地址与内置 GitHub
                加速源，失败时自动切换下一个源，最后回退 GitHub 直连；更新包会校验文件大小、可执行文件头与
                SHA-256，校验通过后在本机安装并自动重启。
                {upd?.install_mode === 'installed'
                  ? '当前为安装版，将静默运行 NSIS 安装包完成更新。'
                  : '当前为便携版，将直接替换程序文件并重启。'}
              </div>
              {updHasUpdate && updPhase === 'available' && upd?.release_notes && (
                <div className="update-notes">{upd.release_notes}</div>
              )}
              {updHasUpdate && (updPhase === 'available' || updPhase === 'error') && upd && (
                <div className="set-msg">
                  {upd.latest_version ? `最新版本 v${upd.latest_version}` : ''}
                  {upd.asset_name ? ` · ${upd.asset_name}` : ''}
                  {upd.asset_size > 0 ? ` · ${fmtBytes(upd.asset_size, settings.unit_binary)}` : ''}
                </div>
              )}
              {updPhase === 'downloading' && upd && (
                <div className="update-progress">
                  <div className="progress">
                    <div className="progress-bar" style={{ width: `${updPct}%` }} />
                  </div>
                  <div className="set-msg">
                    已下载 {fmtBytes(upd.downloaded, settings.unit_binary)}
                    {upd.total_size > 0 ? ` / ${fmtBytes(upd.total_size, settings.unit_binary)}` : ''}
                    {` · ${fmtRate(upd.speed_bps, settings.unit_binary)}`}
                    {upd.source ? ` · ${upd.source}` : ''}
                  </div>
                </div>
              )}
              {updPhase === 'ready' && upd && (
                <div className="set-msg">
                  更新包已下载{upd.source ? `（来自 ${upd.source}）` : ''}并通过校验，点击「立即安装并重启」完成更新。
                </div>
              )}
              {updErrorText && (
                <div className={`set-msg ${updPhase === 'error' || updMsg ? 'err-text' : ''}`}>
                  {updErrorText}
                </div>
              )}
            </div>
            <div className="update-actions">
              {updPhase === 'ready' ? (
                <button className="btn btn-primary" disabled={updBusy !== ''} onClick={installUpdate}>
                  {updBusy === 'install' ? '正在重启…' : '立即安装并重启'}
                </button>
              ) : updHasUpdate && (updPhase === 'available' || updPhase === 'error') ? (
                <>
                  <button
                    className="btn btn-primary"
                    disabled={updBusy !== ''}
                    onClick={downloadUpdate}
                  >
                    {updBusy === 'download'
                      ? '正在准备下载…'
                      : updPhase === 'error'
                        ? '重新下载'
                        : '下载更新'}
                  </button>
                  <button className="btn" disabled={updBusy !== ''} onClick={checkUpdate}>
                    {updBusy === 'check' ? '检查中…' : '重新检查'}
                  </button>
                </>
              ) : (
                <button
                  className="btn"
                  disabled={updBusy !== '' || updPhase === 'downloading' || updPhase === 'installing'}
                  onClick={checkUpdate}
                >
                  {updBusy === 'check' || updPhase === 'checking' ? '检查中…' : '检查更新'}
                </button>
              )}
            </div>
          </div>
          <div className="set-row">
            <div>
              <div className="set-label">更新加速地址（可选）</div>
              <div className="set-desc">
                用于加速 GitHub Release 更新包下载的代理前缀，例如 https://gh-proxy.org/ 。可填多个，用逗号分隔，按顺序优先尝试；留空则自动使用内置加速源（gh-proxy.org、ghfile.geekertao.top、gh-proxy.com）并回退 GitHub 直连。修改后自动保存，下次下载生效。
              </div>
            </div>
            <input
              type="text"
              className="input text-input"
              placeholder="留空自动使用内置加速源"
              autoComplete="off"
              spellCheck={false}
              value={updateAccelText}
              onChange={(e) => setUpdateAccelText(e.target.value)}
            />
          </div>
        </section>

        <section className="card set-card">
          <h2>关于</h2>
          <div className="set-desc">
            NetPulse v{meta.version} · Windows 本地网络监视器（Tauri 2 + Rust + WebView2）· 单实例、托盘常驻、窗口位置自动记忆。所有统计数据只保存在本机，没有遥测，也不会向外部上传任何内容。
          </div>
        </section>
      </div>

      <div className="savebar">
        <span className="muted small">
          {err ? <span className="err-text">{err}</span> : saving ? '正在保存…' : savedAt ? '已保存' : '所有更改都会立即自动保存'}
        </span>
      </div>
    </div>
  );
}