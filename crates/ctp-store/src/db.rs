use crate::error::{Result, StoreError};
use crate::schema;
use ctp_core::date::now_iso;
use ctp_core::rate::Rate;
use rusqlite::{Connection, OptionalExtension};
use std::sync::atomic::{AtomicU32, Ordering};

/// 打开文件库并完成 PRAGMA 设置（外键、WAL、忙等待）。
pub fn open(path: &str) -> Result<Connection> {
    if let Some(parent) = std::path::Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| StoreError::Inconsistent(format!("无法创建目录 {parent:?}：{e}")))?;
        }
    }
    let conn = Connection::open(path)?;
    configure(&conn)?;
    // WAL 只能对文件库设置；用 query_row 读取返回的 journal_mode，避免 execute 报「返回了结果」
    let _: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
    Ok(conn)
}

/// 内存库（测试与自检用），不设 WAL。
pub fn open_in_memory() -> Result<Connection> {
    let conn = Connection::open_in_memory()?;
    configure(&conn)?;
    Ok(conn)
}

fn configure(conn: &Connection) -> Result<()> {
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "busy_timeout", 5000)?;
    // R-68（C5）：WAL + NORMAL 只保证「库不损坏」，不保证「最近已提交事务不丢」
    // （掉电时 WAL 里已提交但未 checkpoint 的帧可能丢失）。账目系统宁可多一次
    // fsync：FULL 让每次提交都落盘。单机单用户场景，千行导入多花的秒级时间可接受。
    conn.pragma_update(None, "synchronous", "FULL")?;
    // R-67：附件以 BLOB 入库，替换 / 删除时 SQLite 只把旧页标记为空闲，
    // 旧文件内容仍以明文留在文件里（默认 secure_delete = OFF），用十六进制工具就能捞出来。
    // 打开即清零，配合 `compact` 一起用：前者管「内容不残留」，后者管「文件缩回去」。
    conn.pragma_update(None, "secure_delete", "ON")?;
    // R-85：SQLite 默认页缓存只有 2 MB、mmap 关闭，而台账 / 拨款的四个视图每次刷新
    // 都要重扫整表。这三个都是**连接级**设置，后台导入 / 导出线程每次 `open` 也会生效。
    // 只影响读性能与内存占用，不改变持久化级别（synchronous 仍为 FULL）。
    conn.pragma_update(None, "cache_size", -65536)?; // 负数 = KiB，即 64 MB
    conn.pragma_update(None, "mmap_size", 268_435_456_i64)?; // 256 MB 地址空间，按需映射
    conn.pragma_update(None, "temp_store", "MEMORY")?; // ORDER BY / 临时表走内存
    Ok(())
}

/// 物理回收：把空闲页还给文件系统，并把 WAL 里的结果合并回主库。
///
/// 只写大 BLOB 的表做 `UPDATE` / `DELETE` 时，SQLite 把旧页挂到 freelist 上复用，
/// **文件高水位不会回落** —— 10 MB 附件换成 1 MB 后，库文件仍是 10 MB。
/// 只有 `VACUUM` 会重建整个库；而 WAL 模式下 `VACUUM` 的结果先是落在 WAL 里，
/// 必须再 `wal_checkpoint(TRUNCATE)`，主库文件的大小才会真的变小（漏了这步会以为没生效）。
///
/// 调用方负责把频率压住：只在附件体积确实变小时调用，别每次写都跑一遍。
pub fn compact(conn: &Connection) -> Result<()> {
    // VACUUM 不能在事务里执行，必须在业务事务提交之后调用
    conn.execute_batch("VACUUM")?;
    let mode: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
    if mode.eq_ignore_ascii_case("wal") {
        // 返回 (busy, log, checkpointed)，这里只关心它跑完；内存库不会是 WAL
        let (_busy, _log, _done): (i64, i64, i64) =
            conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })?;
    }
    Ok(())
}

/// 首次打开时建库：建表 + 建索引 + 建视图；重复执行幂等，**不删除任何已有数据**。
///
/// 本软件尚未正式投用，库内均为演示数据，因此不提供迁移功能：结构变更直接改 DDL，
/// 旧库由部署方删除后重新生成。这样读到的每一列都由当前 DDL 保证，
/// 不存在「旧形态 + 兼容分支」带来的口径分叉，也不存在启动时的隐式改写。
///
/// 与旧版 `migrate` 的区别：无版本守卫、无补列 / 删列、无枚举改写、无同名单位去重、
/// 无序号校准、无旧日志搬迁；`sys_meta` 里也不再写 `schema_version` / `tol_bp`。
pub fn init_schema(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    for (_, sql) in schema::table_statements() {
        tx.execute_batch(sql)?;
    }
    for sql in schema::index_statements() {
        tx.execute_batch(sql)?;
    }
    // 视图依赖表，且 v_payment_ledger 依赖 v_contract_summary；
    // view_statements() 的顺序已按依赖排好，直接顺序建即可。
    for (_, sql) in schema::view_statements() {
        tx.execute_batch(&sql)?;
    }
    tx.commit()?;
    Ok(())
}

/// 只读结构校验：确认现有库具备当前 DDL 定义的全部表与列；视图列不齐另行告警。
///
/// 与 `init_schema` 的分工：`CREATE IF NOT EXISTS` 会**静默补建**缺失的表 / 视图，
/// 但不会给已有表补列，也不会更新已有视图的定义。因此必须在 `init_schema`
/// 之后调用本函数，把「缺表 / 缺列」在启动时就暴露出来，而不是拖到某次业务读写
/// 才失败、甚至让业务在半损坏的表上继续写。
///
/// **分级判定**（用户 2026-12-11 确认）：
/// - 表缺失 / 表缺列 → 返回 `Err`，界面阻止启动。这是真正会让业务写坏的结构损坏。
/// - 视图列不齐 → 作为 `Ok(Vec<String>)` 的警告返回，**不阻止启动**。
///   原因：`CREATE VIEW IF NOT EXISTS` 无法更新已有视图，存量库（含 dist/data/ctp.db）
///   普遍带旧版视图；视图只影响查询结果列、不影响表数据完整性，且历史库一直可正常打开，
///   强行拦截会把正在使用的库挡在门外，违背「不破坏现有 ctp.db」基线。
///
/// 期望列集合不另写一份清单：在内存临时库上执行当前 `schema` 的 DDL，
/// 用 `PRAGMA table_info` 读出的列就是唯一口径来源，DDL 改动自动生效。
/// 只报**缺失**（库里少表 / 少列 / 视图少列），不报多余列——本软件不做迁移，
/// 多余列不影响当前读写，不应把未来库误判为损坏。
///
/// 本函数不写任何数据：连接参数是 `&Connection`，全程只读 PRAGMA 与内存临时库。
/// 返回值是「视图警告列表」；空列表表示表与视图都齐备。
pub fn verify_schema(conn: &Connection) -> Result<Vec<String>> {
    // 内存临时库按当前 DDL 重建一份「期望结构」，作为唯一口径来源
    let expected = Connection::open_in_memory()?;
    for (_, sql) in schema::table_statements() {
        expected.execute_batch(sql)?;
    }
    for (_, sql) in schema::view_statements() {
        expected.execute_batch(&sql)?;
    }

    // 表：库侧少表或少列都要报错。table_info 对不存在的对象返回空集，
    // 因此「缺表」自然落入「期望列全部缺失」的分支。
    let mut hard_problems: Vec<String> = Vec::new();
    for (name, _) in schema::table_statements() {
        diff_columns(&expected, conn, name, "表", &mut hard_problems)?;
    }
    if !hard_problems.is_empty() {
        return Err(StoreError::Inconsistent(format!(
            "数据库结构校验失败（{}）：{}。表结构不完整会导致业务写入异常，本软件不提供迁移，请备份后删除该库重新生成。",
            schema::SCHEMA_VERSION,
            hard_problems.join("；")
        )));
    }

    // 视图：列为警告，不阻止启动（见上方分级说明）。
    let mut view_warnings: Vec<String> = Vec::new();
    for (name, _) in schema::view_statements() {
        diff_columns(&expected, conn, name, "视图", &mut view_warnings)?;
    }
    if !view_warnings.is_empty() {
        view_warnings.push(format!(
            "以上视图定义与当前结构版本 {} 不一致（多为旧版视图未被 CREATE VIEW IF NOT EXISTS 更新）；\
             表数据完整，程序继续启动。如需完全对齐视图，请备份后删除该库重新生成。",
            schema::SCHEMA_VERSION
        ));
    }
    Ok(view_warnings)
}

/// 比对单个对象的列：把实际库缺少的期望列写入 `problems`。
fn diff_columns(
    expected: &Connection,
    actual: &Connection,
    name: &str,
    kind: &str,
    problems: &mut Vec<String>,
) -> Result<()> {
    let want = table_columns(expected, name)?;
    let got = table_columns(actual, name)?;
    let missing: Vec<&str> = want
        .iter()
        .filter(|c| !got.iter().any(|g| g.eq_ignore_ascii_case(c)))
        .map(String::as_str)
        .collect();
    if !missing.is_empty() {
        problems.push(format!("{kind} {name} 缺少 {}", missing.join(", ")));
    }
    Ok(())
}

/// 取对象（表或视图）的列名集合；对象不存在时返回空集。
fn table_columns(conn: &Connection, name: &str) -> Result<Vec<String>> {
    // name 来自 schema.rs 的编译期常量，非外部输入，直接拼进 PRAGMA 是安全的
    let sql = format!("PRAGMA table_info({name})");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(1))?;
    let mut out = Vec::new();
    for row in rows {
        out.push(row?);
    }
    Ok(out)
}

pub fn get_meta(conn: &Connection, key: &str) -> Result<Option<String>> {
    let v = conn
        .query_row(
            "SELECT meta_value FROM sys_meta WHERE meta_key = ?1",
            [key],
            |r| r.get::<_, Option<String>>(0),
        )
        .optional()?
        .flatten();
    Ok(v)
}

pub fn set_meta(conn: &Connection, key: &str, value: &str, operator: &str) -> Result<()> {
    let now = now_iso();
    conn.execute(
        "INSERT INTO sys_meta(meta_key, meta_value, created_at, created_by, updated_at, updated_by, version) \
         VALUES (?1, ?2, ?3, ?4, ?3, ?4, 1) \
         ON CONFLICT(meta_key) DO UPDATE SET \
            meta_value = excluded.meta_value, updated_at = excluded.updated_at, \
            updated_by = excluded.updated_by, version = sys_meta.version + 1",
        rusqlite::params![key, value, now, operator],
    )?;
    Ok(())
}

/// 超付容差（BR-15）：**业务口径固定为 0**，界面与命令行都没有配置入口。
///
/// 保留函数签名是为了让「容差」这一业务概念有唯一取数点；不读 `sys_meta`，
/// 也不会被任何写入影响。
pub fn tolerance(_conn: &Connection) -> Result<Rate> {
    Ok(Rate::ZERO)
}

/// 业务流水号：唯一入口，事务内自增（4.2.4 目标态写法，本期即用）。
pub fn next_sequence(conn: &Connection, scope_key: &str) -> Result<i64> {
    let now = now_iso();
    let v: i64 = conn.query_row(
        "INSERT INTO sys_sequence(scope_key, next_val, created_at, updated_at, version) \
         VALUES (?1, 1, ?2, ?2, 1) \
         ON CONFLICT(scope_key) DO UPDATE SET \
            next_val = sys_sequence.next_val + 1, updated_at = excluded.updated_at, \
            version = sys_sequence.version + 1 \
         RETURNING next_val",
        rusqlite::params![scope_key, now],
        |r| r.get(0),
    )?;
    Ok(v)
}

/// 日志保留上限（R-31）：超过就静默裁掉最旧的若干条，防止库无限膨胀。
///
/// 5 万条按每天 50 次操作算约三年，日常使用不会触发；触发时用户仍可在
/// 「操作日志」页看到最近的全部记录。
pub const AUDIT_KEEP_MAX: i64 = 50_000;

/// 把用户输入的关键词当**字面子串**处理，不允许 `%` / `_` 变成 LIKE 通配。
///
/// 必须与 SQL 里的 `ESCAPE '\'` 配套。日志清理与按项目汇总的关键词筛选用同一实现，
/// 避免「搜一个 % 就命中全表」把按条件清理伪装成全部清理。
pub fn like_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// 写一条操作日志。返回 `Err` **只表示这条日志没插进去**。
///
/// 裁剪（超过 5 万条删最旧）是下游的空间维护，失败不影响本条日志已落库的事实，
/// 且下次写入会重试；把它的错误也返回会让「批次审计日志失败」的告警误报。
pub fn insert_audit_log(
    conn: &Connection,
    target_type: &str,
    target_id: &str,
    target_label: Option<&str>,
    action: &str,
    detail: Option<&str>,
    operator_id: &str,
) -> Result<()> {
    conn.execute(
        "INSERT INTO sys_audit_log(id, target_type, target_id, target_label, action, detail, operator_id, created_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        rusqlite::params![
            ctp_core::ids::new_id("LOG"),
            target_type,
            target_id,
            target_label,
            action,
            detail,
            operator_id,
            now_iso()
        ],
    )?;
    // R-85：裁剪口径从「每条日志都 COUNT」改为「每 N 条一次」。
    // 批量导入每行都会写一条日志，原来千行导入要做千次全表计数（上限 5 万行），
    // 与「逐行事务」叠加后成为导入耗时的主要放大项。裁剪晚几条不影响正确性。
    let tick = AUDIT_WRITE_TICK.fetch_add(1, Ordering::Relaxed) + 1;
    if tick.is_multiple_of(AUDIT_PRUNE_EVERY) {
        let _ = prune_audit_log(conn);
    }
    Ok(())
}

/// 审计裁剪的触发间隔（R-85）：每写这么多条日志才做一次 `COUNT(*)`。
pub const AUDIT_PRUNE_EVERY: u32 = 200;

/// 进程内写日志计数。只用于触发裁剪，不做任何持久化，也不参与业务判定。
static AUDIT_WRITE_TICK: AtomicU32 = AtomicU32::new(0);

/// 启动时裁一次：旧库可能已超过保留上限，而进程内计数从 0 开始。
///
/// 与「每 N 条裁一次」互补 —— 前者管存量，后者管增量。失败只是这次没裁，
/// 不影响启动，也不影响日志条目本身。
pub fn prune_audit_log_now(conn: &Connection) -> Result<()> {
    prune_audit_log(conn)
}

/// 超上限才裁：先 count（走索引，毫秒级），避免每次写入都跑一条带 OFFSET 的删除。
/// 裁剪本身不写日志，否则「写日志 → 裁剪 → 又写日志」会自我循环。
/// 顺序只按 id：id 形如 LOG-{12 位十六进制毫秒}-{序号}，固定宽度使字典序 == 时间序，
/// 比秒级粒度的 created_at 更可靠（同秒不误裁新的）。
fn prune_audit_log(conn: &Connection) -> Result<()> {
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM sys_audit_log", [], |r| r.get(0))?;
    if n > AUDIT_KEEP_MAX {
        conn.execute(
            "DELETE FROM sys_audit_log WHERE id IN ( \
                 SELECT id FROM sys_audit_log \
                 ORDER BY id DESC LIMIT -1 OFFSET ?1)",
            rusqlite::params![AUDIT_KEEP_MAX],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R-88：正常库（含全部表与视图）校验通过，无警告。
    #[test]
    fn 结构校验对当前库通过() {
        let mut conn = open_in_memory().unwrap();
        init_schema(&mut conn).unwrap();
        assert!(
            verify_schema(&conn).unwrap().is_empty(),
            "齐备的库不应有告警"
        );
    }

    /// R-88：已有表缺列必须在启动时报错，并点名缺失列——这正是 CREATE IF NOT EXISTS
    /// 补不了、旧库静默带伤的场景。
    #[test]
    fn 结构校验拦截缺列() {
        let mut conn = open_in_memory().unwrap();
        init_schema(&mut conn).unwrap();
        conn.execute_batch("ALTER TABLE sys_meta DROP COLUMN version")
            .unwrap();
        let err = verify_schema(&conn).unwrap_err().to_string();
        assert!(err.contains("sys_meta"), "错误应指出对象：{err}");
        assert!(err.contains("version"), "错误应指出缺失列：{err}");
        assert!(
            err.contains("结构校验失败"),
            "错误应给出可操作的提示：{err}"
        );
    }

    /// R-88：旧视图列不齐只作警告、不阻止启动（与「缺表缺列阻止启动」分级）。
    #[test]
    fn 结构校验对旧视图只告警不拦截() {
        let mut conn = open_in_memory().unwrap();
        init_schema(&mut conn).unwrap();
        // 用一个列大幅减少的同名视图替换，模拟旧版视图定义
        conn.execute_batch(
            "DROP VIEW v_payment_period; \
             CREATE VIEW v_payment_period AS SELECT project_id FROM pay_payment",
        )
        .unwrap();
        let warnings = verify_schema(&conn).unwrap();
        assert!(
            warnings.iter().any(|w| w.contains("v_payment_period")),
            "告警应指出视图：{warnings:?}"
        );
        assert!(
            warnings.iter().any(|w| w.contains("period_month")),
            "告警应指出视图缺失列：{warnings:?}"
        );
    }

    /// R-88：只报缺失、不报多余——库里多一列不应被误判为结构损坏。
    #[test]
    fn 结构校验容忍多余列() {
        let mut conn = open_in_memory().unwrap();
        init_schema(&mut conn).unwrap();
        conn.execute_batch("ALTER TABLE sys_meta ADD COLUMN future_col TEXT")
            .unwrap();
        assert!(verify_schema(&conn).unwrap().is_empty());
    }

    /// R-68（C5）：账目库必须是 FULL。WAL + NORMAL 只保证不损坏、不保证
    /// 掉电时最近已提交事务还在；这里钉住级别，防止日后被「优化」回 NORMAL。
    #[test]
    fn 持久化级别与删除清零() {
        let conn = open_in_memory().unwrap();
        let sync: i64 = conn
            .query_row("PRAGMA synchronous", [], |r| r.get(0))
            .unwrap();
        assert_eq!(sync, 2, "FULL=2；NORMAL=1 会在掉电时丢已提交事务");
        let secure: i64 = conn
            .query_row("PRAGMA secure_delete", [], |r| r.get(0))
            .unwrap();
        assert_eq!(secure, 1, "附件删掉后旧字节不能留在库文件里");
    }

    /// R-85：读优化三项是连接级配置；`mmap_size` 对内存库无效，只校验能设下去的两项。
    /// 同时确认没有为性能把持久化级别降回 NORMAL。
    #[test]
    fn 读优化_pragma_生效且不牺牲持久化() {
        let conn = open_in_memory().unwrap();
        let cache: i64 = conn
            .query_row("PRAGMA cache_size", [], |r| r.get(0))
            .unwrap();
        assert_eq!(cache, -65536, "64 MB 页缓存：负数表示 KiB");
        let temp: i64 = conn
            .query_row("PRAGMA temp_store", [], |r| r.get(0))
            .unwrap();
        assert_eq!(temp, 2, "MEMORY=2，ORDER BY 不落临时文件");
        let sync: i64 = conn
            .query_row("PRAGMA synchronous", [], |r| r.get(0))
            .unwrap();
        assert_eq!(sync, 2, "读优化不得顺手把 synchronous 降成 NORMAL");
    }

    /// R-85：启动时裁剪入口可在未超限的库上安全调用，不改动任何日志。
    #[test]
    fn 启动裁剪对未超限的库是空操作() {
        let mut conn = open_in_memory().unwrap();
        init_schema(&mut conn).unwrap();
        for i in 0..3 {
            insert_audit_log(
                &conn,
                "ct_contract",
                &format!("CT-{i}"),
                None,
                "CREATE",
                None,
                "t",
            )
            .unwrap();
        }
        prune_audit_log_now(&conn).unwrap();
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM sys_audit_log", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 3, "未超过保留上限时不得删除任何日志");
        // 常量本身就说明它是「稀疏触发」：每条日志都裁一次等于没改。
        const { assert!(AUDIT_PRUNE_EVERY > 1) };
    }

    /// 建库幂等：重复执行不覆盖 sys_meta、不丢日志、不重建视图打断读取。
    #[test]
    fn 建库幂等且不覆盖已有数据() {
        let mut conn = open_in_memory().unwrap();
        init_schema(&mut conn).unwrap();
        set_meta(&conn, "keep_me", "yes", "t").unwrap();
        insert_audit_log(
            &conn,
            "ct_contract",
            "CT-1",
            Some("甲合同"),
            "CREATE",
            Some("建库后写入"),
            "t",
        )
        .unwrap();
        init_schema(&mut conn).unwrap();
        assert_eq!(get_meta(&conn, "keep_me").unwrap().as_deref(), Some("yes"));
        let n: i64 = conn
            .query_row("SELECT COUNT(*) FROM sys_audit_log", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
        for (name, _) in schema::view_statements() {
            conn.execute_batch(&format!("SELECT * FROM {name} LIMIT 1"))
                .unwrap_or_else(|e| panic!("视图 {name} 不可用：{e}"));
        }
    }

    /// 去掉迁移后库内不再有版本标记，界面直接显示编译期常量；容差恒为 0。
    #[test]
    fn 建库不写版本标记与容差键() {
        let mut conn = open_in_memory().unwrap();
        init_schema(&mut conn).unwrap();
        assert!(get_meta(&conn, "schema_version").unwrap().is_none());
        assert!(get_meta(&conn, "tol_bp").unwrap().is_none());
        assert_eq!(tolerance(&conn).unwrap().bp(), 0);
        // 即使有人手工往 sys_meta 塞了非 0 容差，也不参与额度计算
        set_meta(&conn, "tol_bp", "100", "t").unwrap();
        assert_eq!(tolerance(&conn).unwrap().bp(), 0);
    }

    /// 建一个独立的文件库，返回 (连接, 库路径)。
    /// 用进程 id 隔离，避免并行测试互相删文件。
    fn temp_db(tag: &str) -> (Connection, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("ctp-{tag}-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("t.db");
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
        let conn = open(path.to_str().unwrap()).unwrap();
        (conn, path)
    }

    fn drop_db(conn: Connection, path: &std::path::Path) {
        drop(conn);
        for suffix in ["", "-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
        }
    }

    fn contains(hay: &[u8], needle: &[u8]) -> bool {
        hay.windows(needle.len()).any(|w| w == needle)
    }

    /// R-67：附件换成小文件后，库文件必须真的缩小。
    #[test]
    fn 压缩把空闲页还给文件系统() {
        let (conn, path) = temp_db("compact");
        conn.execute_batch("CREATE TABLE t(id TEXT PRIMARY KEY, b BLOB)")
            .unwrap();
        let big = vec![b'X'; 3 * 1024 * 1024];
        conn.execute("INSERT INTO t VALUES('a', ?1)", rusqlite::params![&big])
            .unwrap();
        compact(&conn).unwrap();
        let before = std::fs::metadata(&path).unwrap().len();

        let small = vec![b'Y'; 64 * 1024];
        conn.execute(
            "UPDATE t SET b = ?1 WHERE id = 'a'",
            rusqlite::params![&small],
        )
        .unwrap();
        compact(&conn).unwrap();
        let after = std::fs::metadata(&path).unwrap().len();

        assert!(
            before > 2 * 1024 * 1024,
            "前置：写入 3 MB 后文件应该够大，实际 {before}"
        );
        assert!(
            after * 4 < before,
            "压缩后应显著变小，实际 {before} → {after}"
        );
        let len: i64 = conn
            .query_row("SELECT length(b) FROM t WHERE id = 'a'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(len, small.len() as i64);
        drop_db(conn, &path);
    }

    /// R-67：secure_delete 开启后，覆盖写不会把旧内容以明文留在库文件里。
    #[test]
    fn 覆盖写不把旧字节留在文件里() {
        let (conn, path) = temp_db("secure");
        conn.execute_batch("CREATE TABLE t(id TEXT PRIMARY KEY, b BLOB)")
            .unwrap();
        let mut old = b"OLDMARK-UNIQUE-PAYLOAD".to_vec();
        old.extend(std::iter::repeat_n(b'Q', 200_000));
        conn.execute("INSERT INTO t VALUES('a', ?1)", rusqlite::params![&old])
            .unwrap();
        let new = vec![b'N'; 1_000];
        conn.execute(
            "UPDATE t SET b = ?1 WHERE id = 'a'",
            rusqlite::params![&new],
        )
        .unwrap();
        let _: (i64, i64, i64) = conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        let raw = std::fs::read(&path).unwrap();
        assert!(
            !contains(&raw, b"OLDMARK-UNIQUE-PAYLOAD"),
            "被覆盖的旧内容仍能从库文件里搜到，说明 secure_delete 没生效"
        );
        drop_db(conn, &path);
    }
}
