use std::cmp::Ordering;
use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::path::PathBuf;

/// SQLite lands later; slice = run-notes.md-style scratchpad + in-memory priority queue (no raw AV retention).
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
}
impl Store {
    pub fn new(notes: impl Into<PathBuf>) -> Self {
        Self {
            notes_path: Some(notes.into()),
            queue: BinaryHeap::new(),
            next_seq: 0,
        }
    }
    pub fn push(&mut self, t: Task) {
        let seq = self.next_seq;
        self.next_seq = self.next_seq.wrapping_add(1);
        let priority = Reverse(t.priority);
        self.queue.push(Queued {
            priority,
            seq: Reverse(seq),
            task: t,
        });
    }
    pub fn pop(&mut self) -> Option<Task> {
        self.queue.pop().map(|q| q.task)
    }
    pub fn len(&self) -> usize {
        self.queue.len()
    }
    pub fn is_empty(&self) -> bool {
        self.queue.is_empty()
    }
    pub fn append_note(&self, line: &str) -> Result<(), String> {
        let p = self.notes_path.clone().ok_or("no notes path")?;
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
}
