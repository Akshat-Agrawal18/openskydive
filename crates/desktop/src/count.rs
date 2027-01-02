//! Counting users, only if the person said yes: once a day, a random number and
//! the kind of computer. Nothing else is sent.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// The saved answer, random number and last day counted, one per line.
pub struct Counter {
    path: PathBuf,
    /// `None` until the person has answered.
    pub choice: Option<bool>,
    id: String,
    day: u64,
}

impl Counter {
    pub fn load(path: PathBuf) -> Self {
        let text = std::fs::read_to_string(&path).unwrap_or_default();
        let mut lines = text.lines();
        let choice = match lines.next() {
            Some("yes") => Some(true),
            Some("no") => Some(false),
            _ => None,
        };
        // Only accept a well-formed UUID from disk; anything else (edited
        // file, quotes/newlines) is discarded and regenerated on count.
        let raw_id = lines.next().unwrap_or_default();
        let id = if raw_id.len() == 36
            && raw_id
                .chars()
                .all(|c| c.is_ascii_hexdigit() || c == '-')
        {
            raw_id.to_string()
        } else {
            String::new()
        };
        let day = lines.next().and_then(|d| d.parse().ok()).unwrap_or(0);
        Self {
            path,
            choice,
            id,
            day,
        }
    }

    pub fn set(&mut self, yes: bool) {
        self.choice = Some(yes);
        self.save();
    }

    /// Hands the message to `send` at most once a day, and only after a yes.
    pub fn count(&mut self, today: u64, do_not_track: bool, send: impl FnOnce(String)) {
        if self.choice != Some(true) || do_not_track || self.day == today {
            return;
        }
        if self.id.is_empty() {
            self.id = random_uuid();
        }
        self.day = today;
        self.save();
        send(format!(
            r#"{{"p":"open-skydive","k":"user","id":"{}","os":"windows"}}"#,
            self.id
        ));
    }

    /// `count` with today's date, the DO_NOT_TRACK setting and a background send.
    pub fn count_now(&mut self) {
        let today = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() / 86_400)
            .unwrap_or(0);
        // Any DO_NOT_TRACK value opt-outs, except explicit "0"/"".
        let do_not_track = std::env::var("DO_NOT_TRACK")
            .map(|v| !v.is_empty() && v != "0")
            .unwrap_or(false);
        self.count(today, do_not_track, |body| {
            std::thread::spawn(move || post(&body));
        });
    }

    fn save(&self) {
        let choice = match self.choice {
            Some(true) => "yes",
            Some(false) => "no",
            None => "",
        };
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&self.path, format!("{choice}\n{}\n{}\n", self.id, self.day));
    }
}

/// A version 4 UUID. The standard library's hasher keys come from the system's
/// random source, which is plenty for an anonymous counter.
fn random_uuid() -> String {
    let mut bytes = [0u8; 16];
    for half in bytes.chunks_mut(8) {
        half.copy_from_slice(&RandomState::new().build_hasher().finish().to_le_bytes());
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// One HTTPS POST using Windows' own HTTP library, so the app gains no dependency.
/// Every failure is ignored.
#[cfg(windows)]
fn post(body: &str) {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    type Handle = *mut c_void;
    #[link(name = "winhttp")]
    extern "system" {
        fn WinHttpOpen(
            agent: *const u16,
            access: u32,
            proxy: *const u16,
            bypass: *const u16,
            flags: u32,
        ) -> Handle;
        fn WinHttpSetTimeouts(h: Handle, resolve: i32, connect: i32, send: i32, recv: i32) -> i32;
        fn WinHttpConnect(session: Handle, host: *const u16, port: u16, reserved: u32) -> Handle;
        fn WinHttpOpenRequest(
            connect: Handle,
            verb: *const u16,
            path: *const u16,
            version: *const u16,
            referrer: *const u16,
            accept: *const *const u16,
            flags: u32,
        ) -> Handle;
        fn WinHttpSendRequest(
            request: Handle,
            headers: *const u16,
            headers_len: u32,
            body: *const c_void,
            body_len: u32,
            total_len: u32,
            context: usize,
        ) -> i32;
        fn WinHttpReceiveResponse(request: Handle, reserved: *mut c_void) -> i32;
        fn WinHttpCloseHandle(h: Handle) -> i32;
    }
    const AUTOMATIC_PROXY: u32 = 4;
    const SECURE: u32 = 0x0080_0000;
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (agent, host, verb, path) = (
        wide("OpenSkydive"),
        wide("vqpaedwnplaidxbchcww.supabase.co"),
        wide("POST"),
        wide("/functions/v1/track"),
    );
    // SAFETY: the strings are NUL-terminated and, with the body, outlive every
    // call; each handle is checked before use and closed once.
    unsafe {
        let session = WinHttpOpen(agent.as_ptr(), AUTOMATIC_PROXY, null(), null(), 0);
        if session.is_null() {
            return;
        }
        WinHttpSetTimeouts(session, 3000, 3000, 3000, 3000);
        let connect = WinHttpConnect(session, host.as_ptr(), 443, 0);
        if !connect.is_null() {
            let request = WinHttpOpenRequest(
                connect,
                verb.as_ptr(),
                path.as_ptr(),
                null(),
                null(),
                null(),
                SECURE,
            );
            if !request.is_null() {
                let len = body.len() as u32;
                if WinHttpSendRequest(request, null(), 0, body.as_ptr().cast(), len, len, 0) != 0 {
                    WinHttpReceiveResponse(request, null_mut());
                }
                WinHttpCloseHandle(request);
            }
            WinHttpCloseHandle(connect);
        }
        WinHttpCloseHandle(session);
    }
}

#[cfg(not(windows))]
fn post(_body: &str) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_saved_id_is_discarded() {
        let path = std::env::temp_dir().join(format!("skydive-count-bad-{}", random_uuid()));
        std::fs::write(&path, "yes\n\"injected\n1\n").unwrap();
        let mut c = Counter::load(path.clone());
        assert!(c.id.is_empty(), "non-UUID id must be discarded: {}", c.id);
        let mut sent = Vec::new();
        c.count(5, false, |b| sent.push(b));
        assert_eq!(sent.len(), 1);
        assert!(!sent[0].contains("injected"));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn counts_once_a_day_and_only_after_a_yes() {
        let path = std::env::temp_dir().join(format!("skydive-count-{}", random_uuid()));
        let mut sent = Vec::new();
        let mut counter = Counter::load(path.clone());
        assert_eq!(counter.choice, None);
        counter.count(1, false, |b| sent.push(b));
        counter.set(false);
        counter.count(1, false, |b| sent.push(b));
        assert!(sent.is_empty());

        counter.set(true);
        counter.count(1, false, |b| sent.push(b));
        counter.count(1, false, |b| sent.push(b));
        let mut again = Counter::load(path.clone());
        again.count(2, false, |b| sent.push(b));
        again.count(3, true, |b| sent.push(b));
        assert_eq!(sent.len(), 2);
        assert_eq!(sent[0], sent[1], "the same random number each day");
        assert_eq!(again.id.len(), 36);
        let _ = std::fs::remove_file(path);
    }
}
