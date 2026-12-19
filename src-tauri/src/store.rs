use crate::geo;
use crate::util::{Pair, Split};
use chrono::{Duration, Local};
use rusqlite::{params, Connection, Row, Transaction};
use serde::Serialize;
use std::collections::HashMap;
use std::net::IpAddr;
use std::path::Path;

#[derive(Clone, Serialize, Debug, Default)]
pub struct DayStat {
    pub date: String,
    pub rx: u64,
    pub tx: u64,
    pub lan_rx: u64,
    pub lan_tx: u64,
}

#[derive(Clone, Serialize, Debug, Default)]
pub struct HourStat {
    pub hour: i64,
    pub rx: u64,
    pub tx: u64,
    pub lan_rx: u64,
    pub lan_tx: u64,
}

#[derive(Clone, Serialize, Debug, Default)]
pub struct KeyStat {
    pub name: String,
    pub rx: u64,
    pub tx: u64,
    pub lan_rx: u64,
    pub lan_tx: u64,
}

/// 排行聚合键：(维度, 范围名, 目标, 名称)
/// 维度 skind：0 = 全部，1 = 按网卡，2 = 按 Wi-Fi（SSID），3 = 按进程的远程 IP（scope = 进程名）
/// 目标 target：0 = 进程名，1 = 远程 IP
pub type RankKey = (u8, String, u8, String);

#[derive(Clone, Serialize, Debug, Default)]
pub struct HistoryData {
    pub days: Vec<DayStat>,
    pub total: Pair,
    pub hourly: Vec<HourStat>,
    pub generated_at: u64,
}

#[derive(Clone, Serialize, Debug, Default)]
pub struct PeriodHour {
    pub hour: i64,
    pub rx: u64,
    pub tx: u64,
    pub lan_rx: u64,
    pub lan_tx: u64,
}

/// 某一时段（若干连续整点小时桶）的流量明细，用于历史页点击柱状图下钻
#[derive(Clone, Serialize, Debug, Default)]
pub struct PeriodData {
    pub start: i64,
    pub end: i64,
    pub rx: u64,
    pub tx: u64,
    pub lan_rx: u64,
    pub lan_tx: u64,
    pub hourly: Vec<PeriodHour>,
    pub iface: Vec<KeyStat>,
    pub ssid: Vec<KeyStat>,
    pub proc: Vec<KeyStat>,
    pub remote: Vec<KeyStat>,
}

pub struct Store {
    conn: Connection,
}

fn upsert_total(tx: &Transaction, hour: i64, s: &Split) -> rusqlite::Result<()> {
    let t = s.total();
    tx.prepare_cached(
        "INSERT INTO total_hourly(hour, rx, tx, lan_rx, lan_tx) VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT(hour) DO UPDATE SET rx = rx + excluded.rx, tx = tx + excluded.tx,
             lan_rx = lan_rx + excluded.lan_rx, lan_tx = lan_tx + excluded.lan_tx",
    )?
    .execute(params![
        hour,
        t.rx as i64,
        t.tx as i64,
        s.lan.rx as i64,
        s.lan.tx as i64
    ])?;
    Ok(())
}

fn upsert_named(tx: &Transaction, table: &str, hour: i64, name: &str, s: &Split) -> rusqlite::Result<()> {
    let t = s.total();
    let sql = format!(
        "INSERT INTO {table}(hour, name, rx, tx, lan_rx, lan_tx) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(hour, name) DO UPDATE SET rx = rx + excluded.rx, tx = tx + excluded.tx,
             lan_rx = lan_rx + excluded.lan_rx, lan_tx = lan_tx + excluded.lan_tx"
    );
    tx.prepare_cached(&sql)?.execute(params![
        hour,
        name,
        t.rx as i64,
        t.tx as i64,
        s.lan.rx as i64,
        s.lan.tx as i64
    ])?;
    Ok(())
}

fn upsert_remote(tx: &Transaction, hour: i64, name: &str, s: &Split) -> rusqlite::Result<()> {
    let t = s.total();
    tx.prepare_cached(
        "INSERT INTO remote_hourly(hour, name, rx, tx, lan_rx, lan_tx) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(hour, name) DO UPDATE SET rx = rx + excluded.rx, tx = tx + excluded.tx,
             lan_rx = lan_rx + excluded.lan_rx, lan_tx = lan_tx + excluded.lan_tx",
    )?
    .execute(params![
        hour,
        name,
        t.rx as i64,
        t.tx as i64,
        s.lan.rx as i64,
        s.lan.tx as i64
    ])?;
    Ok(())
}

fn upsert_rank(tx: &Transaction, hour: i64, k: &RankKey, s: &Split) -> rusqlite::Result<()> {
    let t = s.total();
    tx.prepare_cached(
        "INSERT INTO rank_hourly(hour, skind, scope, target, name, rx, tx, lan_rx, lan_tx)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(hour, skind, scope, target, name) DO UPDATE SET rx = rx + excluded.rx, tx = tx + excluded.tx,
             lan_rx = lan_rx + excluded.lan_rx, lan_tx = lan_tx + excluded.lan_tx",
    )?
    .execute(params![
        hour,
        k.0,
        k.1,
        k.2,
        k.3,
        t.rx as i64,
        t.tx as i64,
        s.lan.rx as i64,
        s.lan.tx as i64
    ])?;
    Ok(())
}

/// 旧版本数据库缺少 lan_rx / lan_tx 列时补齐；随后由 backfill_legacy_lan 依据旧版 remote_hourly 的远端 IP 回填
fn ensure_lan_columns(conn: &Connection) {
    let tables = [
        "total_hourly",
        "iface_hourly",
        "proc_hourly",
        "ssid_hourly",
        "remote_hourly",
        "rank_hourly",
    ];
    for t in tables {
        let mut has_lan = false;
        if let Ok(mut st) = conn.prepare(&format!("PRAGMA table_info({t})")) {
            if let Ok(rows) = st.query_map([], |r| r.get::<_, String>(1)) {
                for c in rows.flatten() {
                    if c == "lan_rx" {
                        has_lan = true;
                    }
                }
            }
        }
        if !has_lan {
            let _ = conn.execute(
                &format!("ALTER TABLE {t} ADD COLUMN lan_rx INTEGER NOT NULL DEFAULT 0"),
                [],
            );
            let _ = conn.execute(
                &format!("ALTER TABLE {t} ADD COLUMN lan_tx INTEGER NOT NULL DEFAULT 0"),
                [],
            );
        }
    }
}

fn classify_lan(name: &str) -> bool {
    name.parse::<IpAddr>().map(|ip| geo::is_lan(&ip)).unwrap_or(false)
}

/// 按比例把一个数拆到子集：v 是行总量，part / whole 是同一口径下局域网 / 全部流量
fn scale_part(v: u64, part: u64, whole: u64) -> u64 {
    if whole == 0 || part == 0 {
        return 0;
    }
    let scaled = ((v as u128) * (part as u128) / (whole as u128)) as u64;
    scaled.min(v)
}

/// 升级到局域网 / 外网分流版本时，对旧数据做一次回填（meta.lan_backfill_v1 标记只执行一次）。
/// 旧版没有逐条记录的 LAN/WAN 标记，但 remote_hourly 与 rank_hourly(target=1) 保留了每个远端 IP，
/// 按这些 IP 重新分类可得到该小时（及各网卡 / Wi-Fi 范围）的局域网占比：
/// - total_hourly：按远程 IP 记录汇总出的局域网 / 外网比例拆分
/// - rank_hourly 的远程 IP 行：直接按 IP 判定
/// - iface_hourly / ssid_hourly / rank_hourly 的进程行 / proc_hourly：没有逐条远端信息，
///   按所属范围（无范围数据时按全小时）的远程 IP 占比折算
fn backfill_legacy_lan(conn: &mut Connection) {
    let done: i64 = conn
        .query_row("SELECT COUNT(*) FROM meta WHERE key = 'lan_backfill_v1'", [], |r| {
            r.get::<_, i64>(0)
        })
        .unwrap_or(0);
    if done > 0 {
        return;
    }
    let Ok(dbtx) = conn.transaction() else {
        return;
    };

    let hours: Vec<(i64, u64, u64)> = {
        let mut out = Vec::new();
        if let Ok(mut st) = dbtx.prepare(
            "SELECT hour, rx, tx FROM total_hourly
             WHERE (rx > 0 OR tx > 0) AND lan_rx = 0 AND lan_tx = 0 ORDER BY hour",
        ) {
            if let Ok(rows) = st.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)? as u64,
                    r.get::<_, i64>(2)? as u64,
                ))
            }) {
                for row in rows.flatten() {
                    out.push(row);
                }
            }
        }
        out
    };

    for (hour, total_rx, total_tx) in hours {
        // 1) 该小时 remote_hourly 的远端 IP 分类
        let mut rem: Vec<(String, u64, u64)> = Vec::new();
        if let Ok(mut st) = dbtx.prepare("SELECT name, rx, tx FROM remote_hourly WHERE hour = ?1") {
            if let Ok(rows) = st.query_map(params![hour], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)? as u64,
                    r.get::<_, i64>(2)? as u64,
                ))
            }) {
                for row in rows.flatten() {
                    rem.push(row);
                }
            }
        }
        let (mut lan_rx, mut lan_tx, mut all_rx, mut all_tx) = (0u64, 0u64, 0u64, 0u64);
        for (name, rx, tx) in &rem {
            if classify_lan(name) {
                lan_rx = lan_rx.saturating_add(*rx);
                lan_tx = lan_tx.saturating_add(*tx);
            }
            all_rx = all_rx.saturating_add(*rx);
            all_tx = all_tx.saturating_add(*tx);
        }
        if all_rx + all_tx == 0 {
            // remote_hourly 缺失时退回 rank_hourly 的全部范围远程 IP 行
            if let Ok(mut st) = dbtx.prepare(
                "SELECT name, rx, tx FROM rank_hourly
                 WHERE hour = ?1 AND skind = 0 AND scope = '' AND target = 1",
            ) {
                if let Ok(rows) = st.query_map(params![hour], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)? as u64,
                        r.get::<_, i64>(2)? as u64,
                    ))
                }) {
                    for row in rows.flatten() {
                        if classify_lan(&row.0) {
                            lan_rx = lan_rx.saturating_add(row.1);
                            lan_tx = lan_tx.saturating_add(row.2);
                        }
                        all_rx = all_rx.saturating_add(row.1);
                        all_tx = all_tx.saturating_add(row.2);
                    }
                }
            }
        }
        if all_rx + all_tx == 0 {
            continue; // 没有任何远端记录可参考，保持原状
        }

        let total_lan_rx = scale_part(total_rx, lan_rx, all_rx);
        let total_lan_tx = scale_part(total_tx, lan_tx, all_tx);
        let _ = dbtx.execute(
            "UPDATE total_hourly SET lan_rx = ?1, lan_tx = ?2 WHERE hour = ?3",
            params![total_lan_rx as i64, total_lan_tx as i64, hour],
        );

        // 2) 读取该小时排行行，区分远程 IP 行与进程行
        let mut rank_remote: Vec<(u8, String, String, u64, u64)> = Vec::new();
        let mut rank_proc: Vec<(u8, String, String, u64, u64)> = Vec::new();
        if let Ok(mut st) = dbtx.prepare(
            "SELECT skind, scope, target, name, rx, tx FROM rank_hourly WHERE hour = ?1",
        ) {
            if let Ok(rows) = st.query_map(params![hour], |r| {
                Ok((
                    r.get::<_, i64>(0)? as u8,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)? as u8,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)? as u64,
                    r.get::<_, i64>(5)? as u64,
                ))
            }) {
                for row in rows.flatten() {
                    if row.2 == 1 {
                        rank_remote.push((row.0, row.1, row.3, row.4, row.5));
                    } else {
                        rank_proc.push((row.0, row.1, row.3, row.4, row.5));
                    }
                }
            }
        }

        // 各 (skind, scope) 的局域网 / 全部 比例（来自该范围的远程 IP 行）
        let mut scope: HashMap<(u8, String), (u64, u64, u64, u64)> = HashMap::new();
        for (sk, sc, name, rx, tx) in &rank_remote {
            let e = scope.entry((*sk, sc.clone())).or_insert((0, 0, 0, 0));
            if classify_lan(name) {
                e.0 = e.0.saturating_add(*rx);
                e.1 = e.1.saturating_add(*tx);
            }
            e.2 = e.2.saturating_add(*rx);
            e.3 = e.3.saturating_add(*tx);
        }

        // 远程 IP 行直接按 IP 判定
        for (sk, sc, name, rx, tx) in &rank_remote {
            let (lrx, ltx) = if classify_lan(name) { (*rx, *tx) } else { (0, 0) };
            let _ = dbtx.execute(
                "UPDATE rank_hourly SET lan_rx = ?1, lan_tx = ?2
                 WHERE hour = ?3 AND skind = ?4 AND scope = ?5 AND target = 1 AND name = ?6",
                params![lrx as i64, ltx as i64, hour, *sk as i64, sc, name],
            );
        }

        // 进程排行行按所属范围的远程 IP 占比折算，范围缺失时用全小时占比
        for (sk, sc, name, rx, tx) in &rank_proc {
            let (prx, ptx, trx, ttx) = scope.get(&(*sk, sc.clone())).copied().unwrap_or((0, 0, 0, 0));
            let (part_rx, whole_rx, part_tx, whole_tx) = if trx + ttx > 0 {
                (prx, trx, ptx, ttx)
            } else {
                (lan_rx, all_rx, lan_tx, all_tx)
            };
            let lrx = scale_part(*rx, part_rx, whole_rx);
            let ltx = scale_part(*tx, part_tx, whole_tx);
            let _ = dbtx.execute(
                "UPDATE rank_hourly SET lan_rx = ?1, lan_tx = ?2
                 WHERE hour = ?3 AND skind = ?4 AND scope = ?5 AND target = 0 AND name = ?6",
                params![lrx as i64, ltx as i64, hour, *sk as i64, sc, name],
            );
        }

        // 3) iface_hourly / ssid_hourly：优先用对应范围的远程 IP 占比，否则用全小时占比
        for (table, skind) in [("iface_hourly", 1u8), ("ssid_hourly", 2u8)] {
            let mut items: Vec<(String, u64, u64)> = Vec::new();
            let sql = format!("SELECT name, rx, tx FROM {table} WHERE hour = ?1");
            if let Ok(mut st) = dbtx.prepare(&sql) {
                if let Ok(rows) = st.query_map(params![hour], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)? as u64,
                        r.get::<_, i64>(2)? as u64,
                    ))
                }) {
                    for row in rows.flatten() {
                        items.push(row);
                    }
                }
            }
            for (name, rx, tx) in items {
                let (prx, ptx, trx, ttx) = scope.get(&(skind, name.clone())).copied().unwrap_or((0, 0, 0, 0));
                let (part_rx, whole_rx, part_tx, whole_tx) = if trx + ttx > 0 {
                    (prx, trx, ptx, ttx)
                } else {
                    (lan_rx, all_rx, lan_tx, all_tx)
                };
                let lrx = scale_part(rx, part_rx, whole_rx);
                let ltx = scale_part(tx, part_tx, whole_tx);
                let upd = format!("UPDATE {table} SET lan_rx = ?1, lan_tx = ?2 WHERE hour = ?3 AND name = ?4");
                let _ = dbtx.execute(&upd, params![lrx as i64, ltx as i64, hour, name]);
            }
        }

        // 4) proc_hourly：按全小时远程 IP 占比折算
        let mut procs: Vec<(String, u64, u64)> = Vec::new();
        if let Ok(mut st) = dbtx.prepare("SELECT name, rx, tx FROM proc_hourly WHERE hour = ?1") {
            if let Ok(rows) = st.query_map(params![hour], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)? as u64,
                    r.get::<_, i64>(2)? as u64,
                ))
            }) {
                for row in rows.flatten() {
                    procs.push(row);
                }
            }
        }
        for (name, rx, tx) in procs {
            let lrx = scale_part(rx, lan_rx, all_rx);
            let ltx = scale_part(tx, lan_tx, all_tx);
            let _ = dbtx.execute(
                "UPDATE proc_hourly SET lan_rx = ?1, lan_tx = ?2 WHERE hour = ?3 AND name = ?4",
                params![lrx as i64, ltx as i64, hour, name],
            );
        }
    }

    let _ = dbtx.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES ('lan_backfill_v1', '1')",
        [],
    );
    let _ = dbtx.commit();
}

/// 旧版 remote_hourly 没有 LAN 列：按远端 IP 是否为局域网回填一次（meta.remote_lan_backfill_v1）
fn backfill_remote_lan(conn: &Connection) {
    let done: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM meta WHERE key = 'remote_lan_backfill_v1'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0);
    if done > 0 {
        return;
    }
    let Ok(mut st) =
        conn.prepare("SELECT hour, name, rx, tx FROM remote_hourly WHERE lan_rx = 0 AND lan_tx = 0")
    else {
        return;
    };
    let mut rows: Vec<(i64, String, u64, u64)> = Vec::new();
    if let Ok(iter) = st.query_map([], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, i64>(2)? as u64,
            r.get::<_, i64>(3)? as u64,
        ))
    }) {
        for row in iter.flatten() {
            rows.push(row);
        }
    }
    for (hour, name, rx, tx) in rows {
        if classify_lan(&name) {
            let _ = conn.execute(
                "UPDATE remote_hourly SET lan_rx = ?1, lan_tx = ?2 WHERE hour = ?3 AND name = ?4",
                params![rx as i64, tx as i64, hour, name],
            );
        }
    }
    let _ = conn.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES ('remote_lan_backfill_v1', '1')",
        [],
    );
}

/// 判断是否为拆分前的原始 mihomo 进程名（已拆分的 mihomo-本机 / mihomo-<IP> 不算）
fn is_legacy_mihomo_name(name: &str) -> bool {
    let n = name.trim().to_ascii_lowercase();
    if n.starts_with("mihomo-") {
        return false;
    }
    n.contains("mihomo") || n.starts_with("clash-meta")
}

/// 升级到「mihomo 按来源拆分」版本后，把旧历史里的原始 mihomo 进程行归并到 mihomo-本机，
/// 避免历史页继续显示未拆分的 verge-mihomo.exe（旧数据无法反推来源，保守归入本机）。
/// 只执行一次（meta.mihomo_split_backfill_v1）。
fn backfill_mihomo_split(conn: &mut Connection) {
    let done: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM meta WHERE key = 'mihomo_split_backfill_v1'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap_or(0);
    if done > 0 {
        return;
    }
    let Ok(tx) = conn.transaction() else {
        return;
    };
    // proc_hourly
    {
        let collected = {
            let Ok(mut st) = tx.prepare(
                "SELECT hour, name, rx, tx, lan_rx, lan_tx FROM proc_hourly",
            ) else {
                return;
            };
            let mut del: Vec<(i64, String)> = Vec::new();
            let mut agg: HashMap<i64, (i64, i64, i64, i64)> = HashMap::new();
            if let Ok(iter) = st.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                ))
            }) {
                for (hour, name, rx, tx, lrx, ltx) in iter.flatten() {
                    if is_legacy_mihomo_name(&name) {
                        let e = agg.entry(hour).or_default();
                        e.0 = e.0.saturating_add(rx);
                        e.1 = e.1.saturating_add(tx);
                        e.2 = e.2.saturating_add(lrx);
                        e.3 = e.3.saturating_add(ltx);
                        del.push((hour, name));
                    }
                }
            }
            (del, agg)
        };
        let (del, agg) = collected;
        for (hour, name) in del {
            let _ = tx.execute(
                "DELETE FROM proc_hourly WHERE hour = ?1 AND name = ?2",
                params![hour, name],
            );
        }
        for (hour, (rx, txv, lrx, ltx)) in agg {
            let _ = tx.execute(
                "INSERT INTO proc_hourly(hour, name, rx, tx, lan_rx, lan_tx)
                 VALUES (?1, 'mihomo-本机', ?2, ?3, ?4, ?5)
                 ON CONFLICT(hour, name) DO UPDATE SET
                   rx = rx + excluded.rx, tx = tx + excluded.tx,
                   lan_rx = lan_rx + excluded.lan_rx, lan_tx = lan_tx + excluded.lan_tx",
                params![hour, rx, txv, lrx, ltx],
            );
        }
    }
    // rank_hourly：skind 0/1/2 的进程行（target=0）与 skind=3 的「进程 × 远程 IP」行
    {
        type RKey = (i64, i64, String, i64, String);
        let collected = {
            let Ok(mut st) = tx.prepare(
                "SELECT hour, skind, scope, target, name, rx, tx, lan_rx, lan_tx FROM rank_hourly",
            ) else {
                return;
            };
            let mut del: Vec<RKey> = Vec::new();
            let mut agg: HashMap<RKey, (i64, i64, i64, i64)> = HashMap::new();
            if let Ok(iter) = st.query_map([], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, i64>(8)?,
                ))
            }) {
                for (hour, skind, scope, target, name, rx, tx, lrx, ltx) in iter.flatten() {
                    let renamed = if skind == 3 {
                        if is_legacy_mihomo_name(&scope) {
                            Some((hour, skind, "mihomo-本机".to_string(), target, name.clone()))
                        } else {
                            None
                        }
                    } else if target == 0 && is_legacy_mihomo_name(&name) {
                        Some((hour, skind, scope.clone(), target, "mihomo-本机".to_string()))
                    } else {
                        None
                    };
                    let Some(nk) = renamed else { continue };
                    del.push((hour, skind, scope, target, name));
                    let e = agg.entry(nk).or_default();
                    e.0 = e.0.saturating_add(rx);
                    e.1 = e.1.saturating_add(tx);
                    e.2 = e.2.saturating_add(lrx);
                    e.3 = e.3.saturating_add(ltx);
                }
            }
            (del, agg)
        };
        let (del, agg) = collected;
        for (hour, skind, scope, target, name) in del {
            let _ = tx.execute(
                "DELETE FROM rank_hourly WHERE hour = ?1 AND skind = ?2 AND scope = ?3 AND target = ?4 AND name = ?5",
                params![hour, skind, scope, target, name],
            );
        }
        for ((hour, skind, scope, target, name), (rx, txv, lrx, ltx)) in agg {
            let _ = tx.execute(
                "INSERT INTO rank_hourly(hour, skind, scope, target, name, rx, tx, lan_rx, lan_tx)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(hour, skind, scope, target, name) DO UPDATE SET
                   rx = rx + excluded.rx, tx = tx + excluded.tx,
                   lan_rx = lan_rx + excluded.lan_rx, lan_tx = lan_tx + excluded.lan_tx",
                params![hour, skind, scope, target, name, rx, txv, lrx, ltx],
            );
        }
    }
    let _ = tx.execute(
        "INSERT OR REPLACE INTO meta(key, value) VALUES ('mihomo_split_backfill_v1', '1')",
        [],
    );
    let _ = tx.commit();
}

/// 把数据库行映射为 KeyStat
fn map_keystat(r: &Row, has_lan: bool) -> rusqlite::Result<KeyStat> {
    let name: String = r.get(0)?;
    let rx = r.get::<_, i64>(1)? as u64;
    let tx = r.get::<_, i64>(2)? as u64;
    let (mut lan_rx, mut lan_tx) = if has_lan {
        (r.get::<_, i64>(3)? as u64, r.get::<_, i64>(4)? as u64)
    } else {
        let is_lan = name
            .parse::<IpAddr>()
            .map(|ip| geo::is_lan(&ip))
            .unwrap_or(false);
        if is_lan {
            (rx, tx)
        } else {
            (0, 0)
        }
    };
    if lan_rx > rx {
        lan_rx = rx;
    }
    if lan_tx > tx {
        lan_tx = tx;
    }
    Ok(KeyStat {
        name,
        rx,
        tx,
        lan_rx,
        lan_tx,
    })
}

impl Store {
    pub fn open(path: &Path) -> Result<Store, String> {
        let mut conn = Connection::open(path).map_err(|e| format!("打开数据库失败：{e}"))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS total_hourly(
                 hour INTEGER PRIMARY KEY,
                 rx INTEGER NOT NULL DEFAULT 0, tx INTEGER NOT NULL DEFAULT 0,
                 lan_rx INTEGER NOT NULL DEFAULT 0, lan_tx INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE IF NOT EXISTS iface_hourly(
                 hour INTEGER NOT NULL, name TEXT NOT NULL,
                 rx INTEGER NOT NULL DEFAULT 0, tx INTEGER NOT NULL DEFAULT 0,
                 lan_rx INTEGER NOT NULL DEFAULT 0, lan_tx INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY(hour, name));
             CREATE TABLE IF NOT EXISTS proc_hourly(
                 hour INTEGER NOT NULL, name TEXT NOT NULL,
                 rx INTEGER NOT NULL DEFAULT 0, tx INTEGER NOT NULL DEFAULT 0,
                 lan_rx INTEGER NOT NULL DEFAULT 0, lan_tx INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY(hour, name));
             CREATE TABLE IF NOT EXISTS ssid_hourly(
                 hour INTEGER NOT NULL, name TEXT NOT NULL,
                 rx INTEGER NOT NULL DEFAULT 0, tx INTEGER NOT NULL DEFAULT 0,
                 lan_rx INTEGER NOT NULL DEFAULT 0, lan_tx INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY(hour, name));
             CREATE TABLE IF NOT EXISTS remote_hourly(
                 hour INTEGER NOT NULL, name TEXT NOT NULL,
                 rx INTEGER NOT NULL DEFAULT 0, tx INTEGER NOT NULL DEFAULT 0,
                 lan_rx INTEGER NOT NULL DEFAULT 0, lan_tx INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY(hour, name));
             CREATE TABLE IF NOT EXISTS rank_hourly(
                 hour INTEGER NOT NULL, skind INTEGER NOT NULL, scope TEXT NOT NULL,
                 target INTEGER NOT NULL, name TEXT NOT NULL,
                 rx INTEGER NOT NULL DEFAULT 0, tx INTEGER NOT NULL DEFAULT 0,
                 lan_rx INTEGER NOT NULL DEFAULT 0, lan_tx INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY(hour, skind, scope, target, name));
             CREATE INDEX IF NOT EXISTS idx_iface_hour ON iface_hourly(hour);
             CREATE INDEX IF NOT EXISTS idx_proc_hour ON proc_hourly(hour);
             CREATE INDEX IF NOT EXISTS idx_ssid_hour ON ssid_hourly(hour);
             CREATE INDEX IF NOT EXISTS idx_remote_hour ON remote_hourly(hour);
             CREATE INDEX IF NOT EXISTS idx_rank_key ON rank_hourly(skind, scope, target, hour);
             CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT);",
        )
        .map_err(|e| format!("初始化数据库失败：{e}"))?;
        ensure_lan_columns(&conn);
        backfill_remote_lan(&conn);
        backfill_legacy_lan(&mut conn);
        backfill_mihomo_split(&mut conn);
        Ok(Store { conn })
    }

    /// 把内存聚合的一个小时桶（或其中一批）累加进数据库
    pub fn flush_hourly(
        &mut self,
        hour: i64,
        total: &Split,
        iface: &HashMap<String, Split>,
        proc: &HashMap<String, Split>,
        ssid: &HashMap<String, Split>,
        remote: &HashMap<IpAddr, Split>,
        rank: &HashMap<RankKey, Split>,
    ) -> Result<(), String> {
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        if !total.is_zero() {
            upsert_total(&tx, hour, total).map_err(|e| e.to_string())?;
        }
        for (k, v) in iface {
            if !v.is_zero() {
                upsert_named(&tx, "iface_hourly", hour, k, v).map_err(|e| e.to_string())?;
            }
        }
        for (k, v) in proc {
            if !v.is_zero() {
                upsert_named(&tx, "proc_hourly", hour, k, v).map_err(|e| e.to_string())?;
            }
        }
        for (k, v) in ssid {
            if !v.is_zero() {
                upsert_named(&tx, "ssid_hourly", hour, k, v).map_err(|e| e.to_string())?;
            }
        }
        for (ip, v) in remote {
            if !v.is_zero() {
                upsert_remote(&tx, hour, &ip.to_string(), v).map_err(|e| e.to_string())?;
            }
        }
        for (k, v) in rank {
            if !v.is_zero() {
                upsert_rank(&tx, hour, k, v).map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    /// 清理 retention_days 天之前的桶
    pub fn prune(&mut self, cutoff_hour: i64) -> Result<(), String> {
        let tables = [
            "total_hourly",
            "iface_hourly",
            "proc_hourly",
            "ssid_hourly",
            "remote_hourly",
            "rank_hourly",
        ];
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        for t in tables {
            tx.execute(&format!("DELETE FROM {t} WHERE hour < ?1"), params![cutoff_hour])
                .map_err(|e| e.to_string())?;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    /// 本地时区今天 0 点起的总量（含局域网 / 外网拆分）
    pub fn today_total(&self) -> Split {
        let Some(start) = local_midnight_ts() else {
            return Split::default();
        };
        let start_hour = start - start.rem_euclid(3600);
        let row: Option<(u64, u64, u64, u64)> = self
            .conn
            .query_row(
                "SELECT COALESCE(SUM(rx), 0), COALESCE(SUM(tx), 0),
                        COALESCE(SUM(lan_rx), 0), COALESCE(SUM(lan_tx), 0)
                 FROM total_hourly WHERE hour >= ?1",
                params![start_hour],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)? as u64,
                        row.get::<_, i64>(1)? as u64,
                        row.get::<_, i64>(2)? as u64,
                        row.get::<_, i64>(3)? as u64,
                    ))
                },
            )
            .ok();
        let (rx, tx, lan_rx, lan_tx) = row.unwrap_or_default();
        let lan_rx = lan_rx.min(rx);
        let lan_tx = lan_tx.min(tx);
        Split {
            lan: Pair {
                rx: lan_rx,
                tx: lan_tx,
            },
            wan: Pair {
                rx: rx.saturating_sub(lan_rx),
                tx: tx.saturating_sub(lan_tx),
            },
        }
    }

    pub fn hourly24(&self) -> Vec<HourStat> {
        let now = Local::now().timestamp();
        let cur_hour = now - now.rem_euclid(3600);
        let start = cur_hour - 23 * 3600;
        let mut map: HashMap<i64, (u64, u64, u64, u64)> = HashMap::new();
        if let Ok(mut st) = self.conn.prepare(
            "SELECT hour, rx, tx, lan_rx, lan_tx FROM total_hourly WHERE hour >= ?1 ORDER BY hour",
        ) {
            if let Ok(rows) = st.query_map(params![start], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)? as u64,
                    r.get::<_, i64>(2)? as u64,
                    r.get::<_, i64>(3)? as u64,
                    r.get::<_, i64>(4)? as u64,
                ))
            }) {
                for row in rows.flatten() {
                    map.insert(row.0, (row.1, row.2, row.3, row.4));
                }
            }
        }
        (0..24)
            .map(|i| {
                let h = start + i * 3600;
                let (rx, tx, lan_rx, lan_tx) = map.get(&h).copied().unwrap_or((0, 0, 0, 0));
                HourStat {
                    hour: h,
                    rx,
                    tx,
                    lan_rx: lan_rx.min(rx),
                    lan_tx: lan_tx.min(tx),
                }
            })
            .collect()
    }

    pub fn history(&self, days: u32) -> HistoryData {
        let days = days.clamp(1, 366);
        let now = Local::now().timestamp();
        let cur_hour = now - now.rem_euclid(3600);
        let start_hour = cur_hour - (days as i64) * 86400;
        let mut map: HashMap<String, (u64, u64, u64, u64)> = HashMap::new();
        if let Ok(mut st) = self.conn.prepare(
            "SELECT strftime('%Y-%m-%d', hour, 'unixepoch', 'localtime') AS d,
                    COALESCE(SUM(rx), 0), COALESCE(SUM(tx), 0),
                    COALESCE(SUM(lan_rx), 0), COALESCE(SUM(lan_tx), 0)
             FROM total_hourly WHERE hour >= ?1 GROUP BY d ORDER BY d",
        ) {
            if let Ok(rows) = st.query_map(params![start_hour], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)? as u64,
                    r.get::<_, i64>(2)? as u64,
                    r.get::<_, i64>(3)? as u64,
                    r.get::<_, i64>(4)? as u64,
                ))
            }) {
                for row in rows.flatten() {
                    map.insert(row.0, (row.1, row.2, row.3, row.4));
                }
            }
        }
        let today = Local::now().date_naive();
        let mut out_days = Vec::with_capacity(days as usize);
        let mut total = Pair::default();
        for i in (0..days).rev() {
            let d = (today - Duration::days(i as i64))
                .format("%Y-%m-%d")
                .to_string();
            let (rx, tx, lan_rx, lan_tx) = map.get(&d).copied().unwrap_or((0, 0, 0, 0));
            total.add_rx_tx(rx, tx);
            out_days.push(DayStat {
                date: d,
                rx,
                tx,
                lan_rx: lan_rx.min(rx),
                lan_tx: lan_tx.min(tx),
            });
        }
        HistoryData {
            days: out_days,
            total,
            hourly: self.hourly24(),
            generated_at: crate::util::now_secs() as u64,
        }
    }

    fn breakdown_range(&self, kind: &str, start_hour: i64, end_hour: Option<i64>) -> Vec<KeyStat> {
        let (table, has_lan) = match kind {
            "iface" => ("iface_hourly", true),
            "proc" => ("proc_hourly", true),
            "ssid" => ("ssid_hourly", true),
            "remote" => ("remote_hourly", true),
            _ => return Vec::new(),
        };
        let lan_cols = if has_lan {
            ", COALESCE(SUM(lan_rx), 0) AS lan_rx, COALESCE(SUM(lan_tx), 0) AS lan_tx"
        } else {
            ""
        };
        let cond = if end_hour.is_some() {
            "hour >= ?1 AND hour <= ?2"
        } else {
            "hour >= ?1"
        };
        let sql = format!(
            "SELECT name, COALESCE(SUM(rx), 0) AS rx, COALESCE(SUM(tx), 0) AS tx{lan_cols}
             FROM {table} WHERE {cond} GROUP BY name
             ORDER BY (SUM(rx) + SUM(tx)) DESC LIMIT 300"
        );
        let mut out = Vec::new();
        if let Ok(mut st) = self.conn.prepare(&sql) {
            match end_hour {
                Some(end) => {
                    if let Ok(rows) = st.query_map(params![start_hour, end], |r| map_keystat(r, has_lan)) {
                        for row in rows.flatten() {
                            out.push(row);
                        }
                    }
                }
                None => {
                    if let Ok(rows) = st.query_map(params![start_hour], |r| map_keystat(r, has_lan)) {
                        for row in rows.flatten() {
                            out.push(row);
                        }
                    }
                }
            }
        }
        out
    }

    pub fn breakdown(&self, kind: &str, days: u32) -> Vec<KeyStat> {
        let days = days.clamp(1, 366);
        let now = Local::now().timestamp();
        let cur_hour = now - now.rem_euclid(3600);
        let start_hour = cur_hour - (days as i64) * 86400;
        self.breakdown_range(kind, start_hour, None)
    }

    /// 指定整点小时桶范围 [start_hour, end_hour]（含两端）的流量明细
    pub fn period(&self, start_hour: i64, end_hour: i64) -> PeriodData {
        let mut out = PeriodData {
            start: start_hour,
            end: end_hour,
            ..Default::default()
        };
        if end_hour < start_hour || end_hour - start_hour > 4000 * 3600 {
            return out;
        }
        let row: Option<(u64, u64, u64, u64)> = self
            .conn
            .query_row(
                "SELECT COALESCE(SUM(rx), 0), COALESCE(SUM(tx), 0),
                        COALESCE(SUM(lan_rx), 0), COALESCE(SUM(lan_tx), 0)
                 FROM total_hourly WHERE hour >= ?1 AND hour <= ?2",
                params![start_hour, end_hour],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)? as u64,
                        r.get::<_, i64>(1)? as u64,
                        r.get::<_, i64>(2)? as u64,
                        r.get::<_, i64>(3)? as u64,
                    ))
                },
            )
            .ok();
        let (rx, tx, lan_rx, lan_tx) = row.unwrap_or_default();
        out.rx = rx;
        out.tx = tx;
        out.lan_rx = lan_rx.min(rx);
        out.lan_tx = lan_tx.min(tx);

        if let Ok(mut st) = self.conn.prepare(
            "SELECT hour, rx, tx, lan_rx, lan_tx FROM total_hourly
             WHERE hour >= ?1 AND hour <= ?2 ORDER BY hour",
        ) {
            if let Ok(rows) = st.query_map(params![start_hour, end_hour], |r| {
                Ok(PeriodHour {
                    hour: r.get::<_, i64>(0)?,
                    rx: r.get::<_, i64>(1)? as u64,
                    tx: r.get::<_, i64>(2)? as u64,
                    lan_rx: r.get::<_, i64>(3)? as u64,
                    lan_tx: r.get::<_, i64>(4)? as u64,
                })
            }) {
                for row in rows.flatten() {
                    out.hourly.push(PeriodHour {
                        lan_rx: row.lan_rx.min(row.rx),
                        lan_tx: row.lan_tx.min(row.tx),
                        ..row
                    });
                }
            }
        }

        out.iface = self.breakdown_range("iface", start_hour, Some(end_hour));
        out.ssid = self.breakdown_range("ssid", start_hour, Some(end_hour));
        out.proc = self.breakdown_range("proc", start_hour, Some(end_hour));
        out.remote = self.breakdown_range("remote", start_hour, Some(end_hour));
        out
    }

    /// 某个进程在 [start_hour, end_hour] 内访问不同远程 IP 的流量排行
    pub fn proc_remotes(&self, process: &str, start_hour: i64, end_hour: i64) -> Vec<KeyStat> {
        let mut out = Vec::new();
        if process.trim().is_empty() || end_hour < start_hour || end_hour - start_hour > 4000 * 3600 {
            return out;
        }
        if let Ok(mut st) = self.conn.prepare(
            "SELECT name, COALESCE(SUM(rx), 0) AS rx, COALESCE(SUM(tx), 0) AS tx,
                    COALESCE(SUM(lan_rx), 0) AS lan_rx, COALESCE(SUM(lan_tx), 0) AS lan_tx
             FROM rank_hourly
             WHERE skind = 3 AND scope = ?1 AND target = 1 AND hour >= ?2 AND hour <= ?3
             GROUP BY name ORDER BY (SUM(rx) + SUM(tx)) DESC LIMIT 300",
        ) {
            if let Ok(rows) = st.query_map(params![process, start_hour, end_hour], |r| {
                Ok(KeyStat {
                    name: r.get::<_, String>(0)?,
                    rx: r.get::<_, i64>(1)? as u64,
                    tx: r.get::<_, i64>(2)? as u64,
                    lan_rx: r.get::<_, i64>(3)? as u64,
                    lan_tx: r.get::<_, i64>(4)? as u64,
                })
            }) {
                for row in rows.flatten() {
                    out.push(KeyStat {
                        lan_rx: row.lan_rx.min(row.rx),
                        lan_tx: row.lan_tx.min(row.tx),
                        ..row
                    });
                }
            }
        }
        out
    }

    /// 排行榜聚合：按维度/范围/目标求 [start_hour, +∞) 内的小时桶之和，按总量降序
    pub fn rank_sums(&self, skind: u8, scope: &str, target: u8, start_hour: i64) -> Vec<KeyStat> {
        let mut out = Vec::new();
        if let Ok(mut st) = self.conn.prepare(
            "SELECT name, COALESCE(SUM(rx), 0) AS rx, COALESCE(SUM(tx), 0) AS tx,
                    COALESCE(SUM(lan_rx), 0) AS lan_rx, COALESCE(SUM(lan_tx), 0) AS lan_tx
             FROM rank_hourly
             WHERE skind = ?1 AND scope = ?2 AND target = ?3 AND hour >= ?4
             GROUP BY name ORDER BY (SUM(rx) + SUM(tx)) DESC LIMIT 200",
        ) {
            if let Ok(rows) = st.query_map(params![skind, scope, target, start_hour], |r| {
                Ok(KeyStat {
                    name: r.get::<_, String>(0)?,
                    rx: r.get::<_, i64>(1)? as u64,
                    tx: r.get::<_, i64>(2)? as u64,
                    lan_rx: r.get::<_, i64>(3)? as u64,
                    lan_tx: r.get::<_, i64>(4)? as u64,
                })
            }) {
                for row in rows.flatten() {
                    out.push(KeyStat {
                        lan_rx: row.lan_rx.min(row.rx),
                        lan_tx: row.lan_tx.min(row.tx),
                        ..row
                    });
                }
            }
        }
        out
    }
}

fn local_midnight_ts() -> Option<i64> {
    use chrono::TimeZone;
    let today = Local::now().date_naive();
    let naive = today.and_hms_opt(0, 0, 0)?;
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|d| d.timestamp())
}