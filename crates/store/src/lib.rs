use rusqlite::{params, Connection};
use std::cmp::Ordering;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::path::{Path, PathBuf};

/// Priority: smaller number = more urgent (0 highest). FIFO within equal priority.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub priority: u8,
    pub title: String,
}
impl Task {
    pub fn new(priority: u8, title: impl Into<String>) -> Self {
        Self {
            priority,
            title: title.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RunRecord {
    pub ts_unix: i64,
    pub task: String,
    pub allowed: u32,
    pub confirmed: u32,
    pub blocked: u32,
    pub errors: u32,
    pub live: bool,
}

/// Heap entry: ordered by (Reverse<priority>, Reverse<seq>) only, so Task needs no Ord.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Queued {
    priority: Reverse<u8>,
    seq: Reverse<u64>,
    task: Task,
}
impl Ord for Queued {
    fn cmp(&self, other: &Self) -> Ordering {
        self.priority
            .cmp(&other.priority)
            .then_with(|| self.seq.cmp(&other.seq))
    }
}
impl PartialOrd for Queued {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Default)]
pub struct Store {
    pub notes_path: Option<PathBuf>,
    queue: BinaryHeap<Queued>,
    next_seq: u64,
    conn: Option<Connection>,
}

fn db_path_for(notes: &Path) -> PathBuf {
    notes.with_extension("db")
}

/// Owner-only file perms on Unix (notes/db hold task text). No-op elsewhere
/// (Windows profile ACLs already restrict to the user by default).
fn restrict_perms_unix(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

fn is_symlink(path: &Path) -> bool {
    std::fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

fn i64_to_u32(v: i64) -> u32 {
    if v < 0 {
        0
    } else if v > i64::from(u32::MAX) {
        u32::MAX
    } else {
        v as u32
    }
}

impl Store {
    pub fn new(notes: impl Into<PathBuf>) -> Self {
        let notes_path = Some(notes.into());
        let (conn, queue, next_seq) =
            notes_path
                .as_deref()
                .and_then(Self::open_db)
                .unwrap_or((None, BinaryHeap::new(), 0));
        Self {
            notes_path,
            queue,
            next_seq,
            conn,
        }
    }

    fn open_db(notes: &Path) -> Option<(Option<Connection>, BinaryHeap<Queued>, u64)> {
        let db_path = db_path_for(notes);
        // Refuse a planted symlink at the db path (would redirect writes).
        if is_symlink(&db_path) {
            return None;
        }
        if let Some(par) = db_path.parent() {
            if !par.as_os_str().is_empty() {
                std::fs::create_dir_all(par).ok()?;
            }
        }
        let conn = Connection::open(&db_path).ok()?;
        restrict_perms_unix(&db_path);
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS tasks(seq INTEGER PRIMARY KEY AUTOINCREMENT, priority INTEGER NOT NULL, title TEXT NOT NULL);\
             CREATE TABLE IF NOT EXISTS runs(id INTEGER PRIMARY KEY AUTOINCREMENT, ts_unix INTEGER NOT NULL, task TEXT NOT NULL, allowed INTEGER NOT NULL, confirmed INTEGER NOT NULL, blocked INTEGER NOT NULL, errors INTEGER NOT NULL, live INTEGER NOT NULL);",
        )
        .ok()?;
        let mut stmt = conn
            .prepare(
                "SELECT seq, priority, title FROM tasks ORDER BY priority ASC, seq ASC LIMIT 10000",
            )
            .ok()?;
        let rows = stmt
            .query_map([], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .ok()?;
        let mut queue = BinaryHeap::new();
        let mut next_seq: u64 = 0;
        for row in rows {
            let (seq, priority, title) = row.ok()?;
            let seq_u = if seq < 0 { 0 } else { seq as u64 };
            if seq_u >= next_seq {
                next_seq = seq_u.wrapping_add(1);
            }
            let priority_u8 = priority.clamp(0, 255) as u8;
            queue.push(Queued {
                priority: Reverse(priority_u8),
                seq: Reverse(seq_u),
                task: Task {
                    priority: priority_u8,
                    title,
                },
            });
        }
        drop(stmt);
        Some((Some(conn), queue, next_seq))
    }

    pub fn db_path(&self) -> Option<PathBuf> {
        if self.conn.is_some() {
            self.notes_path.as_ref().map(|p| db_path_for(p))
        } else {
            None
        }
    }

    pub fn push(&mut self, t: Task) {
        let priority = Reverse(t.priority);
        let seq = match &self.conn {
            Some(conn) => {
                match conn.execute(
                    "INSERT INTO tasks(priority, title) VALUES (?1, ?2)",
                    params![i64::from(t.priority), t.title],
                ) {
                    Ok(_) => {
                        let rowid = conn.last_insert_rowid();
                        let seq_u = if rowid < 0 { 0 } else { rowid as u64 };
                        if seq_u >= self.next_seq {
                            self.next_seq = seq_u.wrapping_add(1);
                        }
                        seq_u
                    }
                    Err(_) => {
                        let s = self.next_seq;
                        self.next_seq = self.next_seq.wrapping_add(1);
                        s
                    }
                }
            }
            None => {
                let s = self.next_seq;
                self.next_seq = self.next_seq.wrapping_add(1);
                s
            }
        };
        self.queue.push(Queued {
            priority,
            seq: Reverse(seq),
            task: t,
        });
    }
    pub fn pop(&mut self) -> Option<Task> {
        let q = self.queue.pop()?;
        if let Some(conn) = &self.conn {
            let _ = conn.execute("DELETE FROM tasks WHERE seq = ?1", params![q.seq.0 as i64]);
        }
        Some(q.task)
    }
    pub fn record_run(&self, r: &RunRecord) -> Result<(), String> {
        let conn = self.conn.as_ref().ok_or("store: no db connection")?;
        conn.execute(
            "INSERT INTO runs(ts_unix, task, allowed, confirmed, blocked, errors, live) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                r.ts_unix,
                r.task,
                i64::from(r.allowed),
                i64::from(r.confirmed),
                i64::from(r.blocked),
                i64::from(r.errors),
                i64::from(r.live as u8)
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }
    pub fn history(&self, limit: usize) -> Result<Vec<RunRecord>, String> {
        let conn = self.conn.as_ref().ok_or("store: no db connection")?;
        // Clamp before the i64 cast: an unbounded `as i64` could wrap
        // negative (SQLite LIMIT -1 = unlimited).
        let limit = limit.min(10_000);
        let mut stmt = conn
            .prepare(
                "SELECT ts_unix, task, allowed, confirmed, blocked, errors, live FROM runs ORDER BY id DESC LIMIT ?1",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![limit as i64], |row| {
                Ok(RunRecord {
                    ts_unix: row.get(0)?,
                    task: row.get(1)?,
                    allowed: i64_to_u32(row.get(2)?),
                    confirmed: i64_to_u32(row.get(3)?),
                    blocked: i64_to_u32(row.get(4)?),
                    errors: i64_to_u32(row.get(5)?),
                    live: row.get::<_, i64>(6)? != 0,
                })
            })
            .map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| e.to_string())?);
        }
        Ok(out)
    }
    pub fn len(&self) -> usize {
        self.queue.len()
    }
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
    pub fn append_note(&self, line: &str) -> Result<(), String> {
        let p = self.notes_path.clone().ok_or("no notes path")?;
        if is_symlink(&p) {
            return Err("store: refusing symlinked notes path".to_string());
        }
        if let Some(par) = p.parent() {
            if !par.as_os_str().is_empty() {
                std::fs::create_dir_all(par).map_err(|e| e.to_string())?;
            }
        }
        let sanitized: String = line
            .chars()
            .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
            .collect();
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&p)
            .map_err(|e| e.to_string())?;
        restrict_perms_unix(&p);
        writeln!(f, "- {sanitized}").map_err(|e| e.to_string())
    }
    pub fn read_notes(&self) -> String {
        self.notes_path
            .as_ref()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_notes(tag: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, AtomicOrdering::SeqCst);
        std::env::temp_dir().join(format!(
            "open-skydive-store-test-{}-{}-{}.md",
            std::process::id(),
            tag,
            n
        ))
    }

    fn cleanup(path: &Path) {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(db_path_for(path));
    }

    #[test]
    fn priority_pop_order() {
        let mut s = Store::new(temp_notes("prio"));
        s.push(Task::new(9, "low"));
        s.push(Task::new(0, "urgent"));
        s.push(Task::new(5, "mid"));
        assert_eq!(s.pop().unwrap().title, "urgent");
        assert_eq!(s.pop().unwrap().title, "mid");
        assert_eq!(s.pop().unwrap().title, "low");
        assert!(s.pop().is_none());
    }

    #[test]
    fn fifo_tie_same_priority() {
        let mut s = Store::new(temp_notes("fifo"));
        s.push(Task::new(3, "first"));
        s.push(Task::new(3, "second"));
        s.push(Task::new(3, "third"));
        assert_eq!(s.pop().unwrap().title, "first");
        assert_eq!(s.pop().unwrap().title, "second");
        assert_eq!(s.pop().unwrap().title, "third");
    }

    #[test]
    fn len_and_is_empty_and_empty_pop() {
        let mut s = Store::new(temp_notes("len"));
        assert!(s.is_empty());
        assert_eq!(s.len(), 0);
        assert!(s.pop().is_none());
        s.push(Task {
            priority: 1,
            title: "a".into(),
        });
        assert!(!s.is_empty());
        assert_eq!(s.len(), 1);
        let _ = s.pop();
        assert!(s.is_empty());
        assert_eq!(s.len(), 0);
    }

    #[test]
    fn append_and_read_notes_round_trip() {
        let path = temp_notes("notes");
        let _ = std::fs::remove_file(&path);
        let s = Store::new(&path);
        s.append_note("hello world").unwrap();
        s.append_note("second note").unwrap();
        let read = s.read_notes();
        assert!(read.contains("- hello world"), "read={read:?}");
        assert!(read.contains("- second note"), "read={read:?}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn newline_in_note_sanitized_no_injection() {
        let path = temp_notes("inject");
        let _ = std::fs::remove_file(&path);
        let s = Store::new(&path);
        s.append_note("evil\n- injected line\r\nalso bad").unwrap();
        let read = s.read_notes();
        let lines: Vec<&str> = read.lines().collect();
        assert_eq!(lines.len(), 1, "read={read:?}");
        assert!(lines[0].starts_with("- evil"), "read={read:?}");
        assert!(!lines.contains(&"- injected line"), "read={read:?}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn queue_persists_across_reopen() {
        let path = temp_notes("persist");
        cleanup(&path);
        {
            let mut s = Store::new(&path);
            assert_eq!(s.db_path(), Some(db_path_for(&path)));
            s.push(Task::new(5, "later"));
            s.push(Task::new(0, "urgent"));
        }
        let mut s = Store::new(&path);
        assert_eq!(s.len(), 2);
        assert_eq!(s.pop().unwrap().title, "urgent");
        assert_eq!(s.pop().unwrap().title, "later");
        assert!(s.pop().is_none());
        drop(s);
        cleanup(&path);
    }

    #[test]
    fn pop_deletes_from_db_after_reopen() {
        let path = temp_notes("popdel");
        cleanup(&path);
        {
            let mut s = Store::new(&path);
            s.push(Task::new(3, "first"));
            s.push(Task::new(3, "second"));
            s.push(Task::new(3, "third"));
            assert_eq!(s.pop().unwrap().title, "first");
        }
        let mut s = Store::new(&path);
        assert_eq!(s.len(), 2);
        assert_eq!(s.pop().unwrap().title, "second");
        assert_eq!(s.pop().unwrap().title, "third");
        assert!(s.pop().is_none());
        drop(s);
        cleanup(&path);
    }

    #[test]
    fn record_run_and_history_roundtrip() {
        let path = temp_notes("history");
        cleanup(&path);
        let r1 = RunRecord {
            ts_unix: 1_700_000_000,
            task: "scan-a".into(),
            allowed: 10,
            confirmed: 2,
            blocked: 3,
            errors: 1,
            live: false,
        };
        let r2 = RunRecord {
            ts_unix: 1_700_000_100,
            task: "scan-b".into(),
            allowed: 20,
            confirmed: 4,
            blocked: 5,
            errors: 0,
            live: true,
        };
        {
            let s = Store::new(&path);
            s.record_run(&r1).unwrap();
            s.record_run(&r2).unwrap();
            assert_eq!(s.history(10).unwrap(), vec![r2.clone(), r1.clone()]);
            assert_eq!(s.history(1).unwrap(), vec![r2.clone()]);
        }
        let s = Store::new(&path);
        assert_eq!(s.history(10).unwrap(), vec![r2, r1]);
        drop(s);
        cleanup(&path);
    }

    #[test]
    fn history_and_record_run_error_when_no_db() {
        let s = Store {
            notes_path: Some(temp_notes("nodb")),
            queue: BinaryHeap::new(),
            next_seq: 0,
            conn: None,
        };
        assert_eq!(s.db_path(), None);
        let r = RunRecord {
            ts_unix: 1,
            task: "x".into(),
            allowed: 0,
            confirmed: 0,
            blocked: 0,
            errors: 0,
            live: false,
        };
        assert_eq!(s.record_run(&r).unwrap_err(), "store: no db connection");
        assert_eq!(s.history(5).unwrap_err(), "store: no db connection");
    }
}
