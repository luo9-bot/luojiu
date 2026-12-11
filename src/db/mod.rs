//! 唯一的权威状态库
//!
//! 这一层存在的理由：状态曾经散在六种持久化惯例里（`thread_local`、
//! 进程内 `RwLock`、整文件 JSON、每群 JSON、每群 SQLite、append-only jsonl），
//! 各自有各自的生命周期，靠纪律保持同步。结果是**激活状态根本没落盘**——
//! 从后台开启/关闭一个对话在重启后消失；而拉黑写在 `blocklist.json` 里，
//! 与内存里的集合是两份真相。
//!
//! 这里给出一个 SQLite（WAL）作为**唯一写者**：进程内一个连接、一把锁，
//! 写操作串行；读可以另外开只读连接（WAL 下写不阻塞读）。
//!
//! `scope` 用枚举而不是 `'private' | 'group'` 字面量：调用点不可能拼错，
//! 存储格式只在 [`Scope::as_str`] 一处出现。

use std::path::Path;
use std::sync::{Mutex, OnceLock};

use rusqlite::{Connection, OptionalExtension};

use crate::util::MutexExt;

mod conversation;
pub(crate) mod legacy;
mod reminder;
mod state_json;
mod usage;
mod working_memory;

pub(crate) use state_json::{read_singleton, read_user, write_singleton, write_user};

pub(crate) use working_memory::{WORKING_MEMORY_KEEP, WorkingMemoryRow};

pub(crate) use reminder::ReminderRow;

/// 状态行的作用域
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scope {
    /// 私聊：`id` 是 user_id
    Private,
    /// 群聊：`id` 是 group_id
    Group,
}

impl Scope {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Scope::Private => "private",
            Scope::Group => "group",
        }
    }
}

/// 谁在改状态——审计要能回答"谁改的"
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Actor {
    /// 启动流程（把配置里的名单并入运行时）
    Boot,
    /// 聊天里的管理命令
    Command,
    /// Web 后台
    Admin,
}

impl Actor {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Actor::Boot => "boot",
            Actor::Command => "command",
            Actor::Admin => "admin",
        }
    }
}

/// 存储层错误
#[derive(Debug)]
pub(crate) enum DbError {
    /// 打不开库（路径、权限、磁盘）
    Open(String),
    /// SQL 执行失败
    Sql(String),
}

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DbError::Open(source) => write!(f, "状态库打不开: {source}"),
            DbError::Sql(source) => write!(f, "状态库执行失败: {source}"),
        }
    }
}

impl From<rusqlite::Error> for DbError {
    fn from(error: rusqlite::Error) -> Self {
        DbError::Sql(error.to_string())
    }
}

/// 一条后台操作审计
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AuditEntry {
    pub actor: String,
    pub command: String,
    pub detail: String,
    pub created_at: i64,
}

/// 状态库 schema
///
/// 放在独立 `.sql` 文件里而不是 Rust 字符串字面量里：SQL 注释中的引号会
/// 提前闭合字面量（这个错我犯过三次），而独立文件还有语法高亮，
/// 也能被独立校验。
const SCHEMA: &str = include_str!("schema.sql");

/// 测试临时目录名去重（并行测试不能撞同一个目录）
#[cfg(test)]
static TEMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);


/// 进程级单例状态：每个子系统有自己的行
///
/// 用枚举而不是裸表名字符串：调用点不可能拼错，而表名只在
/// [`SingletonState::table`] 一处出现（因此拼进 SQL 的是固定字面量，
/// 不存在注入面）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SingletonState {
    /// 认知偏差（`memory::cognitive_biases`）
    CognitiveBiases,
    /// 注意力模型（`conversation::attention`）
    Attention,
}

impl SingletonState {
    fn table(self) -> &'static str {
        match self {
            SingletonState::CognitiveBiases => "cognitive_biases",
            SingletonState::Attention => "attention_state",
        }
    }
}

/// 按用户一行的子系统状态
///
/// 与 [`SingletonState`] 的区别是基数：这里是每人一行，因此读写都是
/// 主键操作，而不是"读整份 / 写整份"。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PerUserState {
    /// 人物档案（`person_info`）
    Person,
    /// 关系（`person_info::relationship`）
    Relationship,
}

impl PerUserState {
    fn table(self) -> &'static str {
        match self {
            PerUserState::Person => "person",
            PerUserState::Relationship => "relationship",
        }
    }

    /// 载荷列名
    ///
    /// 两张表建表时各起了名字（`person.profile` / `relationship.state`），
    /// 通用 SQL 必须跟着走：写死 `state` 会让人物档案在**新建库**上每次
    /// 读写都报 `no such column`，而调用方只 warn 兜底——读到的永远是
    /// 默认档案，写入永远丢失，表面上却一切正常。
    fn column(self) -> &'static str {
        match self {
            PerUserState::Person => "profile",
            PerUserState::Relationship => "state",
        }
    }
}

/// 影子观测的一个形态
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TurnShadowStat {
    pub shape: String,
    pub total: u64,
    /// 其中在严格 Turn 契约下会被判为不合法的次数
    pub invalid: u64,
}

/// 一次模型调用的用量
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApiUsage {
    pub ts: i64,
    pub model: String,
    pub prompt_name: String,
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub total_tokens: u32,
    pub cache_hit: u32,
    pub cache_miss: u32,
}

/// 终身累计（不受明细裁剪影响）
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct ApiUsageTotals {
    pub calls: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub cache_hit: u64,
    pub cache_miss: u64,
}

/// 按 prompt 分组的终身累计
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApiUsageByPrompt {
    pub prompt_name: String,
    pub calls: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub cache_hit: u64,
    pub cache_miss: u64,
}

/// 明细保留条数上限
pub(crate) const API_USAGE_KEEP: i64 = 10_000;


/// 状态库句柄：进程内唯一的写连接
pub(crate) struct Db {
    conn: Mutex<Connection>,
}

impl Db {
    /// 打开（或创建）状态库
    pub(crate) fn open(path: &Path) -> Result<Self, DbError> {
        if let Some(parent) = path.parent()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            return Err(DbError::Open(e.to_string()));
        }
        let conn = Connection::open(path).map_err(|e| DbError::Open(e.to_string()))?;
        Self::prepare(conn)
    }

    /// 内存库（测试用）：schema 与生产完全一致，避免测试与线上分叉
    pub(crate) fn open_in_memory() -> Result<Self, DbError> {
        let conn = Connection::open_in_memory().map_err(|e| DbError::Open(e.to_string()))?;
        Self::prepare(conn)
    }

    fn prepare(conn: Connection) -> Result<Self, DbError> {
        conn.execute_batch(SCHEMA)?;
        // 已存在的库不会因 CREATE TABLE IF NOT EXISTS 长出新列，这里补齐
        reminder::migrate(&conn);
        // WAL：写不阻塞读，断电可恢复
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| DbError::Open(e.to_string()))?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|e| DbError::Open(e.to_string()))?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|e| DbError::Open(e.to_string()))?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// 借出写连接。
    ///
    /// 锁被毒化只意味着某次写入中断，连接与已提交数据仍然自洽，
    /// 因此取回内部值继续用，而不是让整个插件因一次中断永久失去状态库。
    fn with_conn<T>(
        &self,
        f: impl FnOnce(&Connection) -> Result<T, DbError>,
    ) -> Result<T, DbError> {
        let guard = self.conn.lock_recover();
        f(&guard)
    }

    // ── 激活状态 ────────────────────────────────────────────────

    /// 开启/关闭一个会话；返回状态是否真的变化
    pub(crate) fn set_activation(
        &self,
        scope: Scope,
        id: u64,
        enabled: bool,
    ) -> Result<bool, DbError> {
        self.with_conn(|conn| {
            if enabled {
                let changed = conn.execute(
                    "INSERT OR IGNORE INTO activation (scope, id, enabled_at) VALUES (?1, ?2, ?3)",
                    rusqlite::params![scope.as_str(), id, crate::util::now_secs()],
                )?;
                Ok(changed > 0)
            } else {
                let changed = conn.execute(
                    "DELETE FROM activation WHERE scope = ?1 AND id = ?2",
                    rusqlite::params![scope.as_str(), id],
                )?;
                Ok(changed > 0)
            }
        })
    }

    pub(crate) fn activations(&self, scope: Scope) -> Result<Vec<u64>, DbError> {
        self.with_conn(|conn| {
            let mut statement =
                conn.prepare("SELECT id FROM activation WHERE scope = ?1 ORDER BY enabled_at, id")?;
            let rows = statement.query_map(rusqlite::params![scope.as_str()], |row| row.get(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    // ── 黑名单 ──────────────────────────────────────────────────

    /// 拉黑；重复拉黑不覆盖原有原因与时间
    pub(crate) fn add_blocked(&self, user_id: u64, reason: &str) -> Result<bool, DbError> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "INSERT OR IGNORE INTO blocklist (user_id, reason, created_at) VALUES (?1, ?2, ?3)",
                rusqlite::params![user_id, reason, crate::util::now_secs()],
            )?;
            Ok(changed > 0)
        })
    }

    pub(crate) fn remove_blocked(&self, user_id: u64) -> Result<bool, DbError> {
        self.with_conn(|conn| {
            let changed = conn.execute(
                "DELETE FROM blocklist WHERE user_id = ?1",
                rusqlite::params![user_id],
            )?;
            Ok(changed > 0)
        })
    }

    pub(crate) fn blocked_users(&self) -> Result<Vec<u64>, DbError> {
        self.with_conn(|conn| {
            let mut statement = conn.prepare("SELECT user_id FROM blocklist ORDER BY user_id")?;
            let rows = statement.query_map([], |row| row.get(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    pub(crate) fn blocked_count(&self) -> Result<usize, DbError> {
        self.with_conn(|conn| {
            let count: i64 =
                conn.query_row("SELECT COUNT(*) FROM blocklist", [], |row| row.get(0))?;
            Ok(count as usize)
        })
    }

    // ── 情绪状态 ────────────────────────────────────────────────

    /// 读一个用户的情绪状态原始 JSON；没有记录时返回 `None`
    ///
    /// 主键查询：这一步取代了"为了一个用户解析整份 `emotion.json`"。
    pub(crate) fn emotion_state(&self, user_id: u64) -> Result<Option<String>, DbError> {
        self.with_conn(|conn| {
            let found = conn
                .query_row(
                    "SELECT state FROM emotion WHERE user_id = ?1",
                    rusqlite::params![user_id],
                    |row| row.get::<_, String>(0),
                )
                .optional()?;
            Ok(found)
        })
    }

    /// 写入一个用户的情绪状态
    pub(crate) fn set_emotion_state(&self, user_id: u64, state: &str) -> Result<(), DbError> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO emotion (user_id, state, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(user_id) DO UPDATE SET state = excluded.state, updated_at = excluded.updated_at",
                rusqlite::params![user_id, state, crate::util::now_secs()],
            )?;
            Ok(())
        })
    }

    /// 一次写入多个用户的情绪状态（衰减批处理用）
    ///
    /// 放在一个事务里：一批 N 个用户要么全落盘，要么一个都不落，
    /// 不会留下"衰减了一半"的状态。
    pub(crate) fn set_emotion_states(&self, states: &[(u64, String)]) -> Result<(), DbError> {
        if states.is_empty() {
            return Ok(());
        }
        self.with_conn(|conn| {
            let now = crate::util::now_secs();
            let transaction = conn.unchecked_transaction()?;
            {
                let mut statement = transaction.prepare(
                    "INSERT INTO emotion (user_id, state, updated_at) VALUES (?1, ?2, ?3)
                     ON CONFLICT(user_id) DO UPDATE SET state = excluded.state, updated_at = excluded.updated_at",
                )?;
                for (user_id, state) in states {
                    statement.execute(rusqlite::params![user_id, state, now])?;
                }
            }
            transaction.commit()?;
            Ok(())
        })
    }

    pub(crate) fn emotion_user_count(&self) -> Result<usize, DbError> {
        self.with_conn(|conn| {
            let count: i64 =
                conn.query_row("SELECT COUNT(*) FROM emotion", [], |row| row.get(0))?;
            Ok(count as usize)
        })
    }

    /// 所有用户的情绪状态（供后台列表视图）
    pub(crate) fn all_emotion_states(&self) -> Result<Vec<(u64, String)>, DbError> {
        self.with_conn(|conn| {
            let mut statement =
                conn.prepare("SELECT user_id, state FROM emotion ORDER BY user_id")?;
            let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// 把当前库一致地快照到指定路径
    ///
    /// 用 SQLite 自己的 `VACUUM INTO`，**不要**直接复制 `.db` 文件：
    /// WAL 里可能还有尚未合并的已提交数据，复制出来的快照会缺东西。
    /// 目标路径必须不存在（这是 `VACUUM INTO` 的约束）。
    pub(crate) fn snapshot_into(&self, path: &Path) -> Result<(), DbError> {
        if path.exists() {
            std::fs::remove_file(path)
                .map_err(|e| DbError::Open(format!("清理旧快照 {}: {e}", path.display())))?;
        }
        let target = path
            .to_str()
            .ok_or_else(|| DbError::Open("快照路径不是合法 UTF-8".to_string()))?;
        self.with_conn(|conn| {
            conn.execute("VACUUM INTO ?1", rusqlite::params![target])?;
            Ok(())
        })
    }


    /// 用整库快照覆盖当前状态库
    ///
    /// 不直接覆盖 `.db` 文件：连接还开着，WAL 里可能还有未合并页，
    /// 文件级替换会同时丢掉两边。这里用 `ATTACH` 把快照挂进来、逐表复制，
    /// 全程在同一把写锁内完成——读方要么看到恢复前，要么看到恢复后。
    pub(crate) fn restore_from_snapshot(&self, snapshot: &Path) -> Result<(), DbError> {
        let target = snapshot
            .to_str()
            .ok_or_else(|| DbError::Open("快照路径不是合法 UTF-8".to_string()))?;
        self.with_conn(|conn| {
            // 逐表 DELETE/INSERT 期间外键会互相打架；恢复的是一致快照，关掉再打开
            conn.execute_batch("PRAGMA foreign_keys = OFF")?;
            conn.execute("ATTACH DATABASE ?1 AS snapshot", rusqlite::params![target])?;
            let outcome = (|| -> Result<(), DbError> {
                let tables: Vec<String> = {
                    let mut statement = conn.prepare(
                        "SELECT name FROM snapshot.sqlite_master \
                         WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
                    )?;
                    let rows = statement.query_map([], |row| row.get::<_, String>(0))?;
                    rows.collect::<rusqlite::Result<Vec<_>>>()?
                };
                conn.execute_batch("BEGIN IMMEDIATE")?;
                for table in &tables {
                    conn.execute(&format!("DELETE FROM main.\"{table}\""), [])?;
                    conn.execute(
                        &format!("INSERT INTO main.\"{table}\" SELECT * FROM snapshot.\"{table}\""),
                        [],
                    )?;
                }
                conn.execute_batch("COMMIT")?;
                Ok(())
            })();
            if outcome.is_err() {
                conn.execute_batch("ROLLBACK").ok();
            }
            conn.execute_batch("DETACH DATABASE snapshot").ok();
            conn.execute_batch("PRAGMA foreign_keys = ON").ok();
            outcome
        })
    }

    // ── 进程级单例状态 ──────────────────────────────────────────

    /// 读某个子系统的单例状态；没有记录时返回 `None`
    pub(crate) fn singleton_state(&self, which: SingletonState) -> Result<Option<String>, DbError> {
        // 表名来自 `SingletonState::table()` 的固定字面量，不含外部输入
        let sql = format!("SELECT state FROM {} WHERE id = 1", which.table());
        self.with_conn(|conn| {
            let found = conn
                .query_row(&sql, [], |row| row.get::<_, String>(0))
                .optional()?;
            Ok(found)
        })
    }

    /// 写某个子系统的单例状态
    ///
    /// 只 UPSERT 自己那一行：另一个子系统的行不会被本次写入触碰，
    /// 这正是原先把两部分塞进同一个 JSON 时丢失更新的根因。
    pub(crate) fn set_singleton_state(
        &self,
        which: SingletonState,
        state: &str,
    ) -> Result<(), DbError> {
        let sql = format!(
            "INSERT INTO {} (id, state, updated_at) VALUES (1, ?1, ?2)
             ON CONFLICT(id) DO UPDATE SET state = excluded.state, updated_at = excluded.updated_at",
            which.table()
        );
        self.with_conn(|conn| {
            conn.execute(&sql, rusqlite::params![state, crate::util::now_secs()])?;
            Ok(())
        })
    }

    // ── 配额 ────────────────────────────────────────────────────

    /// 跨天重置：日期不同则清空计数，返回是否发生了重置
    pub(crate) fn quota_roll_day(&self, day: &str) -> Result<bool, DbError> {
        self.with_conn(|conn| {
            let stored: Option<String> = conn
                .query_row("SELECT day FROM quota_meta WHERE id = 1", [], |row| {
                    row.get(0)
                })
                .optional()?;
            if stored.as_deref() == Some(day) {
                return Ok(false);
            }
            let transaction = conn.unchecked_transaction()?;
            transaction.execute("DELETE FROM quota_segment", [])?;
            transaction.execute(
                "INSERT INTO quota_meta (id, day) VALUES (1, ?1)
                 ON CONFLICT(id) DO UPDATE SET day = excluded.day",
                rusqlite::params![day],
            )?;
            transaction.commit()?;
            Ok(true)
        })
    }

    pub(crate) fn quota_segment_count(
        &self,
        group_id: u64,
        segment_start: u64,
    ) -> Result<u32, DbError> {
        self.with_conn(|conn| {
            let count: Option<i64> = conn
                .query_row(
                    "SELECT count FROM quota_segment WHERE group_id = ?1 AND segment_start = ?2",
                    rusqlite::params![group_id, segment_start],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(count.unwrap_or(0).max(0) as u32)
        })
    }

    /// 检查并扣减一个配额名额；返回是否允许（`false` = 本段已用尽）
    ///
    /// "读计数 → 比较 → 加一"必须在**一个事务**里：否则两个线程同时看到
    /// "还剩一个名额"就会都放行。
    pub(crate) fn quota_consume(
        &self,
        group_id: u64,
        segment_start: u64,
        max: u32,
    ) -> Result<bool, DbError> {
        self.with_conn(|conn| {
            let transaction = conn.unchecked_transaction()?;
            let current: Option<i64> = transaction
                .query_row(
                    "SELECT count FROM quota_segment WHERE group_id = ?1 AND segment_start = ?2",
                    rusqlite::params![group_id, segment_start],
                    |row| row.get(0),
                )
                .optional()?;
            if current.unwrap_or(0) >= max as i64 {
                // 未提交即返回：事务被丢弃（回滚），而这里本来也没有写入
                return Ok(false);
            }
            transaction.execute(
                "INSERT INTO quota_segment (group_id, segment_start, count) VALUES (?1, ?2, 1)
                 ON CONFLICT(group_id, segment_start) DO UPDATE SET count = count + 1",
                rusqlite::params![group_id, segment_start],
            )?;
            transaction.commit()?;
            Ok(true)
        })
    }

    /// 迁移用：直接写入一个段的计数（不做 +1）
    pub(crate) fn quota_set_segment_count(
        &self,
        group_id: u64,
        segment_start: u64,
        count: u32,
    ) -> Result<(), DbError> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO quota_segment (group_id, segment_start, count) VALUES (?1, ?2, ?3)
                 ON CONFLICT(group_id, segment_start) DO UPDATE SET count = excluded.count",
                rusqlite::params![group_id, segment_start, count],
            )?;
            Ok(())
        })
    }

    // ── 按用户一行的状态 ────────────────────────────────────────

    /// 读某个用户的记录；没有则 `None`
    pub(crate) fn per_user_state(
        &self,
        which: PerUserState,
        user_id: u64,
    ) -> Result<Option<String>, DbError> {
        // 表名与列名都来自 `PerUserState` 的固定字面量，不含外部输入
        let sql = format!(
            "SELECT {} FROM {} WHERE user_id = ?1",
            which.column(),
            which.table()
        );
        self.with_conn(|conn| {
            let found = conn
                .query_row(&sql, rusqlite::params![user_id], |row| {
                    row.get::<_, String>(0)
                })
                .optional()?;
            Ok(found)
        })
    }

    /// 写某个用户的记录（单行 UPSERT）
    pub(crate) fn set_per_user_state(
        &self,
        which: PerUserState,
        user_id: u64,
        state: &str,
    ) -> Result<(), DbError> {
        let sql = format!(
            "INSERT INTO {table} (user_id, {column}, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(user_id) DO UPDATE SET {column} = excluded.{column},
                                               updated_at = excluded.updated_at",
            table = which.table(),
            column = which.column(),
        );
        self.with_conn(|conn| {
            conn.execute(
                &sql,
                rusqlite::params![user_id, state, crate::util::now_secs()],
            )?;
            Ok(())
        })
    }

    /// 全部记录（供后台列表视图）
    pub(crate) fn all_per_user_states(
        &self,
        which: PerUserState,
    ) -> Result<Vec<(u64, String)>, DbError> {
        let sql = format!(
            "SELECT user_id, {} FROM {} ORDER BY user_id",
            which.column(),
            which.table()
        );
        self.with_conn(|conn| {
            let mut statement = conn.prepare(&sql)?;
            let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    pub(crate) fn per_user_count(&self, which: PerUserState) -> Result<usize, DbError> {
        let sql = format!("SELECT COUNT(*) FROM {}", which.table());
        self.with_conn(|conn| {
            let count: i64 = conn.query_row(&sql, [], |row| row.get(0))?;
            Ok(count as usize)
        })
    }

    // ── Turn 契约影子观测 ───────────────────────────────────────

    /// 记录一次模型输出在**严格 Turn 契约**下会怎样
    ///
    /// 只观测、不干预：写入失败也不影响表达路径。
    pub(crate) fn record_turn_shadow(
        &self,
        shape: &str,
        valid_under_turn: bool,
        detail: &str,
    ) -> Result<(), DbError> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO turn_shadow (ts, shape, valid_under_turn, detail)
                 VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![
                    crate::util::now_secs(),
                    shape,
                    valid_under_turn as i64,
                    detail
                ],
            )?;
            Ok(())
        })
    }

    /// 影子观测汇总：每个形态的次数与其中在严格契约下非法的次数
    pub(crate) fn turn_shadow_summary(
        &self,
        since_ts: i64,
    ) -> Result<Vec<TurnShadowStat>, DbError> {
        self.with_conn(|conn| {
            let mut statement = conn.prepare(
                "SELECT shape,
                        COUNT(*),
                        COALESCE(SUM(CASE WHEN valid_under_turn = 0 THEN 1 ELSE 0 END), 0)
                 FROM turn_shadow WHERE ts >= ?1
                 GROUP BY shape ORDER BY COUNT(*) DESC",
            )?;
            let rows = statement.query_map(rusqlite::params![since_ts], |row| {
                Ok(TurnShadowStat {
                    shape: row.get(0)?,
                    total: row.get::<_, i64>(1)? as u64,
                    invalid: row.get::<_, i64>(2)? as u64,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }

    /// 裁剪过期的影子观测
    pub(crate) fn prune_turn_shadow(&self, before_ts: i64) -> Result<usize, DbError> {
        self.with_conn(|conn| {
            let removed = conn.execute(
                "DELETE FROM turn_shadow WHERE ts < ?1",
                rusqlite::params![before_ts],
            )?;
            Ok(removed)
        })
    }

    // ── 审计 ────────────────────────────────────────────────────
    /// 记录一次后台/命令改动。
    ///
    /// 审计是"后台没有独立写路径"这句话的凭据：任何一次状态改动都能回答
    /// "谁在什么时候改了什么"。
    pub(crate) fn record_audit(
        &self,
        actor: Actor,
        command: &str,
        detail: &str,
    ) -> Result<(), DbError> {
        self.with_conn(|conn| {
            conn.execute(
                "INSERT INTO admin_audit (actor, command, detail, created_at) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![actor.as_str(), command, detail, crate::util::now_secs()],
            )?;
            Ok(())
        })
    }

    pub(crate) fn recent_audit(&self, limit: usize) -> Result<Vec<AuditEntry>, DbError> {
        self.with_conn(|conn| {
            let mut statement = conn.prepare(
                "SELECT actor, command, detail, created_at FROM admin_audit
                 ORDER BY id DESC LIMIT ?1",
            )?;
            let rows = statement.query_map(rusqlite::params![limit as i64], |row| {
                Ok(AuditEntry {
                    actor: row.get(0)?,
                    command: row.get(1)?,
                    detail: row.get(2)?,
                    created_at: row.get(3)?,
                })
            })?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        })
    }
}

/// 进程级状态库
static DB: OnceLock<Db> = OnceLock::new();

/// 数据目录里的状态库路径
fn default_path() -> std::path::PathBuf {
    crate::config::data_dir().join("state.db")
}

/// 初始化（幂等）。启动流程调用一次，其它地方用 [`db`]。
pub(crate) fn init() -> Result<(), DbError> {
    let db = Db::open(&default_path())?;
    // 已经初始化过就沿用既有的（重复调用不是错误）
    let _ = DB.set(db);
    Ok(())
}

/// 取状态库；未显式初始化时惰性打开
///
/// 惰性打开是为了让后台线程（admin）不必依赖启动顺序：拿到的永远是同一个库。
/// 配置尚未就绪时（单元测试、极早的调用）回落到内存库，而不是 panic——
/// 把启动顺序问题变成崩溃只会让调用方更难查。
///
/// **测试构建一律用内存库。** 否则一旦某个测试调用了 `config::init()`，
/// 全局库就变成真实文件：状态跨测试、跨**运行**累积，于是"断言某个计数
/// 等于 2"这类用例会在第十几次运行时失败（实测发生过）。另外测试也不该
/// 往仓库的 `data/` 目录里写状态库。文件路径由 `opens_a_file_backed_db`
/// 单独覆盖。
#[allow(clippy::expect_used)]
pub(crate) fn db() -> &'static Db {
    DB.get_or_init(|| {
        #[cfg(test)]
        {
            Db::open_in_memory().expect("内存状态库必须能打开")
        }
        #[cfg(not(test))]
        match crate::config::try_data_dir() {
            Some(dir) => Db::open(&dir.join("state.db")).unwrap_or_else(|error| {
                tracing::error!(%error, "db: 打开状态库失败，回落到内存库（本次运行的状态不会持久化）");
                Db::open_in_memory().expect("内存状态库必须能打开")
            }),
            None => Db::open_in_memory().expect("内存状态库必须能打开"),
        }
    })
}


#[cfg(test)]
mod tests;
