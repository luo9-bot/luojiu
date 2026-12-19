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

mod audit;
mod conversation;
mod emotion;
pub(crate) mod legacy;
mod quota;
mod reminder;
mod shadow;
mod snapshot;
mod state_json;
mod usage;
mod working_memory;

pub(crate) use shadow::TurnShadowStat;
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
    pub has_image: bool,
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

/// 某一天的用量聚合（东八区日期）
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApiUsageDay {
    pub day: String,
    pub calls: u64,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub image_tokens: u64,
}

/// 按模型分组的用量累计
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ApiUsageByModel {
    pub model: String,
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
        usage::migrate(&conn);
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
