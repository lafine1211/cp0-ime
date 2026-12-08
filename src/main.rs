mod anthy;
mod ffi;
mod ime;
mod romaji;

use ffi::{PollFd, Termios, Winsize};
use ime::{Ime, KeyEvent};
use std::ffi::{c_int, c_void, CString};
use std::sync::atomic::{AtomicBool, Ordering};

static WINCH_FLAG: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_sigwinch(_sig: c_int) {
    WINCH_FLAG.store(true, Ordering::SeqCst);
}

struct RawTermGuard {
    fd: c_int,
    orig: Termios,
    active: bool,
}

impl RawTermGuard {
    fn enter(fd: c_int) -> Option<Self> {
        let mut orig = Termios::default();
        // SAFETY: fd is STDIN_FILENO, orig is valid
        if unsafe { ffi::tcgetattr(fd, &mut orig) } != 0 {
            return None;
        }
        let mut raw = orig;
        // SAFETY: raw is a valid Termios
        unsafe {
            ffi::cfmakeraw(&mut raw);
            ffi::tcsetattr(fd, ffi::TCSANOW, &raw);
        }
        Some(Self {
            fd,
            orig,
            active: true,
        })
    }
}

impl Drop for RawTermGuard {
    fn drop(&mut self) {
        if self.active {
            // SAFETY: restores original terminal attributes
            unsafe {
                ffi::tcsetattr(self.fd, ffi::TCSANOW, &self.orig);
            }
        }
    }
}

fn write_all(fd: c_int, mut data: &[u8]) {
    while !data.is_empty() {
        // SAFETY: data pointer and length are valid
        let n = unsafe { ffi::write(fd, data.as_ptr() as *const c_void, data.len()) };
        if n <= 0 {
            break;
        }
        data = &data[n as usize..];
    }
}

/// Rewrites the child's output for UISTPage.
///
/// UISTPage's Backspace (0x08) moves one cell left and, when that cell is the right half of a
/// wide character, one more cell. Shells already send one 0x08 per cell (bash erases a
/// full-width character with `\b\b\e[K`), so each wide character was erased with 4 cells of
/// movement and the cursor ran into the prompt. `CSI D` moves exactly one cell in UISTPage,
/// so a 0x08 outside escape sequences is sent as `\e[D`.
///
/// It also follows the child's auto-wrap mode (DECAWM, `CSI ? 7 h/l`), so the overlay can turn
/// wrapping off while it draws and put back what the child set.
struct OutputFilter {
    state: OutState,
    csi: Vec<u8>,
    autowrap: bool,
}

impl Default for OutputFilter {
    fn default() -> Self {
        Self {
            state: OutState::Ground,
            csi: Vec::new(),
            autowrap: true,
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum OutState {
    #[default]
    Ground,
    Esc,
    Csi,
    /// OSC/DCS/APC/PM/SOS string, ended by BEL or ESC \.
    Str,
    StrEsc,
}

impl OutputFilter {
    fn filter(&mut self, input: &[u8], out: &mut Vec<u8>) {
        for &b in input {
            match self.state {
                OutState::Ground => {
                    if b == 0x08 {
                        out.extend_from_slice(b"\x1b[D");
                        continue;
                    }
                    if b == 0x1b {
                        self.state = OutState::Esc;
                    }
                }
                OutState::Esc => {
                    if b == b'c' {
                        // RIS (full reset) turns auto-wrap back on.
                        self.autowrap = true;
                    }
                    if b == b'[' {
                        self.csi.clear();
                    }
                    self.state = match b {
                        b'[' => OutState::Csi,
                        b']' | b'P' | b'_' | b'^' | b'X' => OutState::Str,
                        // Intermediate bytes (ESC ( B, ESC # 8, ...) keep the sequence open.
                        0x20..=0x2f => OutState::Esc,
                        0x1b => OutState::Esc,
                        _ => OutState::Ground,
                    };
                }
                OutState::Csi => {
                    if (0x40..=0x7e).contains(&b) {
                        if (b == b'h' || b == b'l') && self.csi.first() == Some(&b'?') {
                            let set = b == b'h';
                            if self.csi[1..].split(|&c| c == b';').any(|p| p == b"7") {
                                self.autowrap = set;
                            }
                        }
                        self.state = OutState::Ground;
                    } else if b == 0x1b {
                        self.state = OutState::Esc;
                    } else if self.csi.len() < 32 {
                        self.csi.push(b);
                    }
                }
                OutState::Str => {
                    if b == 0x07 {
                        self.state = OutState::Ground;
                    } else if b == 0x1b {
                        self.state = OutState::StrEsc;
                    }
                }
                OutState::StrEsc => {
                    self.state = if b == b'\\' { OutState::Ground } else { OutState::Str };
                }
            }
            out.push(b);
        }
    }
}

struct OverlayState {
    drawn_cols: usize,
}

fn fd_readable(fd: c_int, timeout_ms: c_int) -> bool {
    let mut pfd = PollFd {
        fd,
        events: ffi::POLLIN,
        revents: 0,
    };
    // SAFETY: pfd is valid
    let rc = unsafe { ffi::poll(&mut pfd, 1, timeout_ms) };
    rc > 0 && (pfd.revents & ffi::POLLIN) != 0
}

fn terminal_cols() -> usize {
    let mut ws = Winsize::default();
    // SAFETY: TIOCGWINSZ fills ws if stdin is a tty
    if unsafe { ffi::ioctl(ffi::STDIN_FILENO, ffi::TIOCGWINSZ, &mut ws) } == 0 && ws.ws_col > 0 {
        ws.ws_col as usize
    } else {
        80
    }
}

/// Finds a cursor position report `ESC [ row ; col R` and returns `(col, start, end)`.
fn find_cursor_report(buf: &[u8]) -> Option<(usize, usize, usize)> {
    let mut i = 0;
    while i + 1 < buf.len() {
        if buf[i] == 0x1b && buf[i + 1] == b'[' {
            let mut j = i + 2;
            let mut semis = 0;
            let mut col = 0usize;
            let mut digits = 0;
            while j < buf.len() {
                let c = buf[j];
                if c.is_ascii_digit() {
                    if semis == 1 {
                        col = col.saturating_mul(10).saturating_add((c - b'0') as usize);
                    }
                    digits += 1;
                } else if c == b';' && semis == 0 {
                    semis = 1;
                } else {
                    break;
                }
                j += 1;
            }
            if j < buf.len() && buf[j] == b'R' && semis == 1 && digits >= 2 {
                return Some((col, i, j + 1));
            }
        }
        i += 1;
    }
    None
}

/// Asks the terminal where the cursor is (`CSI 6 n`) and returns its 1-based column.
/// Keys typed while waiting are kept in `pending` for the main loop.
fn query_cursor_col(pending: &mut Vec<u8>) -> Option<usize> {
    write_all(ffi::STDOUT_FILENO, b"\x1b[6n");
    let mut got: Vec<u8> = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(200);
    loop {
        if let Some((col, a, b)) = find_cursor_report(&got) {
            pending.extend_from_slice(&got[..a]);
            pending.extend_from_slice(&got[b..]);
            return Some(col);
        }
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if left.is_zero() || !fd_readable(ffi::STDIN_FILENO, left.as_millis().max(1) as c_int) {
            pending.extend_from_slice(&got);
            return None;
        }
        let mut b = [0u8; 256];
        // SAFETY: b is a valid buffer
        let n = unsafe { ffi::read(ffi::STDIN_FILENO, b.as_mut_ptr() as *mut c_void, b.len()) };
        if n <= 0 {
            pending.extend_from_slice(&got);
            return None;
        }
        got.extend_from_slice(&b[..n as usize]);
    }
}

impl OverlayState {
    fn new() -> Self {
        Self { drawn_cols: 0 }
    }

    /// Wrapping stays off while the overlay is drawn or erased: a wrap on the bottom row would
    /// scroll the screen, and `CSI u` would then put the cursor one line below the text.
    fn wrap_guard(seq: &mut Vec<u8>, body: impl FnOnce(&mut Vec<u8>), autowrap: bool) {
        seq.extend_from_slice(b"\x1b[u\x1b[?7l");
        body(seq);
        if autowrap {
            seq.extend_from_slice(b"\x1b[?7h");
        }
        seq.extend_from_slice(b"\x1b[u");
    }

    fn clear(&mut self, autowrap: bool) {
        if self.drawn_cols > 0 {
            let n = self.drawn_cols;
            let mut seq = Vec::with_capacity(24 + n);
            Self::wrap_guard(&mut seq, |s| s.resize(s.len() + n, b' '), autowrap);
            write_all(ffi::STDOUT_FILENO, &seq);
            self.drawn_cols = 0;
        }
    }

    fn draw(&mut self, ime: &Ime, autowrap: bool, pending: &mut Vec<u8>) {
        self.clear(autowrap);
        if ime.render_overlay(usize::MAX).1 == 0 {
            return;
        }
        let cols = terminal_cols();
        let room = match query_cursor_col(pending) {
            Some(col) => cols.saturating_sub(col.saturating_sub(1)),
            None => cols,
        };
        let (rendered, width) = ime.render_overlay(room);
        if width > 0 {
            let mut seq = Vec::with_capacity(rendered.len() + 24);
            seq.extend_from_slice(b"\x1b[s");
            Self::wrap_guard(&mut seq, |s| s.extend_from_slice(rendered.as_bytes()), autowrap);
            // wrap_guard starts with CSI u, which here is the position just saved.
            write_all(ffi::STDOUT_FILENO, &seq);
            self.drawn_cols = width;
        }
    }
}

fn build_child_command() -> Vec<CString> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(pos) = args.iter().position(|a| a == "--") {
        let rest: Vec<CString> = args[pos + 1..]
            .iter()
            .filter_map(|s| CString::new(s.as_str()).ok())
            .collect();
        if !rest.is_empty() {
            return rest;
        }
    }

    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".to_string());
    let mut cmd = vec![CString::new(shell.as_str()).unwrap_or_else(|_| CString::new("/bin/bash").unwrap())];
    if shell.ends_with("bash") {
        if let Ok(home) = std::env::var("HOME") {
            let rc = format!("{home}/.bashrc");
            if std::path::Path::new(&rc).exists() {
                cmd.push(CString::new("--rcfile").unwrap());
                cmd.push(CString::new(rc).unwrap());
            }
        }
    }
    cmd.push(CString::new("-i").unwrap());
    cmd
}

fn read_stdin_with_timeout(timeout_ms: c_int) -> Option<u8> {
    let mut pfd = PollFd {
        fd: ffi::STDIN_FILENO,
        events: ffi::POLLIN,
        revents: 0,
    };
    // SAFETY: pfd is valid
    let rc = unsafe { ffi::poll(&mut pfd, 1, timeout_ms) };
    if rc > 0 && (pfd.revents & ffi::POLLIN) != 0 {
        let mut b = [0u8; 1];
        let n = unsafe { ffi::read(ffi::STDIN_FILENO, b.as_mut_ptr() as *mut c_void, 1) };
        if n == 1 {
            return Some(b[0]);
        }
    }
    None
}

fn parse_stdin_events(buf: &[u8]) -> Vec<KeyEvent> {
    let mut events = Vec::new();
    let mut i = 0;
    while i < buf.len() {
        let b = buf[i];
        if b == 0x1b {
            if i + 2 < buf.len() && (buf[i + 1] == b'[' || buf[i + 1] == b'O') {
                match buf[i + 2] {
                    b'A' => {
                        events.push(KeyEvent::Up);
                        i += 3;
                        continue;
                    }
                    b'B' => {
                        events.push(KeyEvent::Down);
                        i += 3;
                        continue;
                    }
                    b'C' => {
                        events.push(KeyEvent::Right);
                        i += 3;
                        continue;
                    }
                    b'D' => {
                        events.push(KeyEvent::Left);
                        i += 3;
                        continue;
                    }
                    _ => {
                        let start = i;
                        i += 2;
                        while i < buf.len() && !(0x40..=0x7e).contains(&buf[i]) {
                            i += 1;
                        }
                        if i < buf.len() {
                            i += 1;
                        }
                        events.push(KeyEvent::Raw(buf[start..i].to_vec()));
                        continue;
                    }
                }
            } else if i + 1 == buf.len() {
                if let Some(b2) = read_stdin_with_timeout(30) {
                    if b2 == b'[' || b2 == b'O' {
                        if let Some(b3) = read_stdin_with_timeout(30) {
                            match b3 {
                                b'A' => events.push(KeyEvent::Up),
                                b'B' => events.push(KeyEvent::Down),
                                b'C' => events.push(KeyEvent::Right),
                                b'D' => events.push(KeyEvent::Left),
                                _ => events.push(KeyEvent::Raw(vec![0x1b, b2, b3])),
                            }
                            i += 1;
                            continue;
                        }
                    }
                    events.push(KeyEvent::Raw(vec![0x1b, b2]));
                    i += 1;
                    continue;
                } else {
                    events.push(KeyEvent::Esc);
                    i += 1;
                    continue;
                }
            } else {
                events.push(KeyEvent::Esc);
                i += 1;
                continue;
            }
        }

        match b {
            b'\r' | b'\n' => {
                if b == b'\n' {
                    events.push(KeyEvent::Ctrl(0x0a));
                } else {
                    events.push(KeyEvent::Enter);
                }
                i += 1;
            }
            0x7f | 0x08 => {
                events.push(KeyEvent::Backspace);
                i += 1;
            }
            b'\t' => {
                events.push(KeyEvent::Tab);
                i += 1;
            }
            0x01..=0x1a => {
                events.push(KeyEvent::Ctrl(b));
                i += 1;
            }
            0x20..=0x7e => {
                events.push(KeyEvent::Char(b as char));
                i += 1;
            }
            _ => {
                // Multi-byte UTF-8 or raw byte
                let seq_len = if (b & 0xe0) == 0xc0 {
                    2
                } else if (b & 0xf0) == 0xe0 {
                    3
                } else if (b & 0xf8) == 0xf0 {
                    4
                } else {
                    1
                };
                let end = (i + seq_len).min(buf.len());
                if let Ok(s) = std::str::from_utf8(&buf[i..end]) {
                    for c in s.chars() {
                        events.push(KeyEvent::Char(c));
                    }
                } else {
                    events.push(KeyEvent::Raw(buf[i..end].to_vec()));
                }
                i = end;
            }
        }
    }
    events
}

/// Starts in the user's home directory. The launcher starts apps in /usr/share/APPLaunch.
fn change_to_home() {
    let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()) else {
        return;
    };
    if std::env::set_current_dir(&home).is_ok() {
        std::env::set_var("PWD", &home);
    }
}

fn main() {
    change_to_home();
    let mut ws = Winsize {
        ws_row: 24,
        ws_col: 80,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    // SAFETY: TIOCGWINSZ fills ws if stdin is a tty
    unsafe {
        ffi::ioctl(ffi::STDIN_FILENO, ffi::TIOCGWINSZ, &mut ws);
    }

    let mut init_termios = Termios::default();
    let termp = if unsafe { ffi::tcgetattr(ffi::STDIN_FILENO, &mut init_termios) } == 0 {
        init_termios.c_iflag |= ffi::IUTF8;
        &init_termios as *const Termios
    } else {
        std::ptr::null()
    };

    let mut master: c_int = -1;
    let mut slave: c_int = -1;
    // SAFETY: openpty creates a master/slave PTY pair
    if unsafe {
        ffi::openpty(
            &mut master,
            &mut slave,
            std::ptr::null_mut(),
            termp,
            &ws,
        )
    } != 0
    {
        eprintln!("cp0-ime: openpty failed");
        std::process::exit(1);
    }

    let cmd = build_child_command();
    // SAFETY: fork creates child process
    let pid = unsafe { ffi::fork() };
    if pid < 0 {
        eprintln!("cp0-ime: fork failed");
        std::process::exit(1);
    }

    if pid == 0 {
        // Child process
        unsafe {
            ffi::close(master);
            ffi::setsid();
            ffi::ioctl(slave, ffi::TIOCSCTTY, 0 as c_int);
            ffi::dup2(slave, ffi::STDIN_FILENO);
            ffi::dup2(slave, ffi::STDOUT_FILENO);
            ffi::dup2(slave, ffi::STDERR_FILENO);
            if slave > 2 {
                ffi::close(slave);
            }
        }
        std::env::set_var("CP0_IME_ACTIVE", "1");

        let mut ptrs: Vec<*const std::ffi::c_char> = cmd.iter().map(|s| s.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        unsafe {
            ffi::execvp(ptrs[0], ptrs.as_ptr());
            ffi::_exit(127);
        }
    }

    // Parent process
    unsafe {
        ffi::close(slave);
        ffi::signal(ffi::SIGWINCH, handle_sigwinch);
    }

    let _raw_guard = RawTermGuard::enter(ffi::STDIN_FILENO);
    let mut ime = Ime::new();
    let mut overlay = OverlayState::new();

    let mut pfds = [
        PollFd {
            fd: ffi::STDIN_FILENO,
            events: ffi::POLLIN,
            revents: 0,
        },
        PollFd {
            fd: master,
            events: ffi::POLLIN,
            revents: 0,
        },
    ];

    let mut buf = [0u8; 4096];
    let mut out_filter = OutputFilter::default();
    let mut filtered: Vec<u8> = Vec::with_capacity(buf.len() * 3);
    // Keys read while waiting for a cursor position report.
    let mut pending: Vec<u8> = Vec::new();

    loop {
        if WINCH_FLAG.swap(false, Ordering::SeqCst) {
            let mut new_ws = Winsize::default();
            unsafe {
                if ffi::ioctl(ffi::STDIN_FILENO, ffi::TIOCGWINSZ, &mut new_ws) == 0 {
                    ffi::ioctl(master, ffi::TIOCSWINSZ, &new_ws);
                }
            }
        }

        pfds[0].revents = 0;
        pfds[1].revents = 0;

        // SAFETY: pfds is a 2-element array
        let timeout = if pending.is_empty() { 100 } else { 0 };
        let rc = unsafe { ffi::poll(pfds.as_mut_ptr(), 2, timeout) };
        if rc < 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }

        if (pfds[1].revents & ffi::POLLIN) != 0 {
            let n = unsafe { ffi::read(master, buf.as_mut_ptr() as *mut c_void, buf.len()) };
            if n <= 0 {
                break;
            }
            overlay.clear(out_filter.autowrap);
            filtered.clear();
            out_filter.filter(&buf[..n as usize], &mut filtered);
            write_all(ffi::STDOUT_FILENO, &filtered);
            // Draw once the child has finished writing, not after every chunk.
            if !fd_readable(master, 5) {
                overlay.draw(&ime, out_filter.autowrap, &mut pending);
            }
        }

        let mut input: Vec<u8> = std::mem::take(&mut pending);
        if (pfds[0].revents & ffi::POLLIN) != 0 {
            let n = unsafe {
                ffi::read(
                    ffi::STDIN_FILENO,
                    buf.as_mut_ptr() as *mut c_void,
                    buf.len(),
                )
            };
            if n <= 0 {
                break;
            }
            input.extend_from_slice(&buf[..n as usize]);
        }
        if !input.is_empty() {
            let events = parse_stdin_events(&input);
            let mut forwarded = false;
            for ev in events {
                let action = ime.handle_key(ev);
                if !action.forward_to_pty.is_empty() {
                    overlay.clear(out_filter.autowrap);
                    write_all(master, &action.forward_to_pty);
                    forwarded = true;
                }
            }
            if !forwarded {
                overlay.draw(&ime, out_filter.autowrap, &mut pending);
            }
        }

        if (pfds[1].revents & (ffi::POLLHUP | ffi::POLLERR)) != 0 {
            break;
        }

        let mut status: c_int = 0;
        let w = unsafe { ffi::waitpid(pid, &mut status, ffi::WNOHANG) };
        if w == pid {
            overlay.clear(out_filter.autowrap);
            drop(_raw_guard);
            let code = if ffi::wifexited(status) {
                ffi::wexitstatus(status)
            } else {
                128 + ffi::wtermsig(status)
            };
            unsafe { ffi::close(master) };
            std::process::exit(code);
        }
    }

    overlay.clear(out_filter.autowrap);
    drop(_raw_guard);
    unsafe { ffi::close(master) };

    let mut status: c_int = 0;
    let w = unsafe { ffi::waitpid(pid, &mut status, 0) };
    if w == pid && ffi::wifexited(status) {
        std::process::exit(ffi::wexitstatus(status));
    }
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::{find_cursor_report, OutputFilter};

    #[test]
    fn cursor_report_is_found_among_keys() {
        assert_eq!(find_cursor_report(b"\x1b[10;42R"), Some((42, 0, 8)));
        assert_eq!(find_cursor_report(b"ka\x1b[3;7Rn"), Some((7, 2, 8)));
        assert_eq!(find_cursor_report(b"\x1b[A\x1b[2;5R"), Some((5, 3, 9)));
        assert_eq!(find_cursor_report(b"\x1b[A"), None);
        assert_eq!(find_cursor_report(b"\x1b[10;4"), None);
    }

    #[test]
    fn autowrap_follows_the_child() {
        let mut f = OutputFilter::default();
        let mut out = Vec::new();
        assert!(f.autowrap);
        f.filter(b"\x1b[?7l", &mut out);
        assert!(!f.autowrap);
        f.filter(b"\x1b[?25;7h", &mut out);
        assert!(f.autowrap);
        f.filter(b"\x1b[7l", &mut out); // not the private mode
        assert!(f.autowrap);
        f.filter(b"\x1b[?7l\x1bc", &mut out);
        assert!(f.autowrap);
    }

    fn run(chunks: &[&[u8]]) -> Vec<u8> {
        let mut f = OutputFilter::default();
        let mut out = Vec::new();
        for c in chunks {
            f.filter(c, &mut out);
        }
        out
    }

    #[test]
    fn backspace_becomes_cursor_left() {
        // What bash sends to erase one full-width character.
        assert_eq!(run(&[b"\x08\x08\x1b[K"]), b"\x1b[D\x1b[D\x1b[K".to_vec());
    }

    #[test]
    fn utf8_and_plain_text_pass_through() {
        let s = "日本語 abc\r\n".as_bytes();
        assert_eq!(run(&[s]), s.to_vec());
    }

    #[test]
    fn backspace_inside_sequences_is_kept() {
        assert_eq!(run(&[b"\x1b[1\x08m"]), b"\x1b[1\x08m".to_vec());
        assert_eq!(run(&[b"\x1b]0;t\x08\x07\x08"]), b"\x1b]0;t\x08\x07\x1b[D".to_vec());
        assert_eq!(run(&[b"\x1b]0;t\x1b\\\x08"]), b"\x1b]0;t\x1b\\\x1b[D".to_vec());
        assert_eq!(run(&[b"\x1b(B\x08"]), b"\x1b(B\x1b[D".to_vec());
    }

    #[test]
    fn state_survives_split_reads() {
        assert_eq!(run(&[b"\x1b", b"[K\x08"]), b"\x1b[K\x1b[D".to_vec());
        assert_eq!(run(&[b"\x1b[", b"\x08m"]), b"\x1b[\x08m".to_vec());
    }
}
