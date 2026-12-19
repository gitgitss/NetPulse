import { useCallback, useEffect, useRef, useState } from 'react';
import { cmd, type GeoStatus, type MetaInfo, type Settings } from '../api';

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

export default function SettingsPage({ settings, meta, onApply, onAutostart, onElevate }: Props) {
  const [excludedText, setExcludedText] = useState(settings.excluded_processes.join('\n'));
  const [retentionText, setRetentionText] = useState(String(settings.retention_days));
  const [saving, setSaving] = useState(false);
  const [savedAt, setSavedAt] = useState(0);
  const [err, setErr] = useState<string | null>(null);
  const [autoBusy, setAutoBusy] = useState(false);

  const [geo, setGeo] = useState<GeoStatus | null>(null);
  const [geoBusy, setGeoBusy] = useState(false);
  const [geoMsg, setGeoMsg] = useState<string | null>(null);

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
    cmd.geoipStatus()
      .then(setGeo)
      .catch(() => {});
  }, []);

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
              <div className="set-desc">traffic.db（SQLite，小时聚合表）、settings.json、geoip/（GeoLite2 数据库）</div>
            </div>
            <button className="btn" onClick={() => cmd.openDataDir().catch(() => {})}>
              打开目录
            </button>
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