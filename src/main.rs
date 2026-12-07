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

struct OverlayState {
    drawn_cols: usize,
}

impl OverlayState {
    fn new() -> Self {
        Self { drawn_cols: 0 }
    }

    fn clear(&mut self) {
        if self.drawn_cols > 0 {
            let mut seq = Vec::with_capacity(16 + self.drawn_cols);
            seq.extend_from_slice(b"\x1b[u");
            seq.resize(seq.len() + self.drawn_cols, b' ');
            seq.extend_from_slice(b"\x1b[u");
            write_all(ffi::STDOUT_FILENO, &seq);
            self.drawn_cols = 0;
        }
    }

    fn draw(&mut self, ime: &Ime) {
        self.clear();
        let (rendered, cols) = ime.render_overlay();
        if cols > 0 {
            let mut seq = Vec::with_capacity(rendered.len() + 12);
            seq.extend_from_slice(b"\x1b[s");
            seq.extend_from_slice(rendered.as_bytes());
            seq.extend_from_slice(b"\x1b[u");
            write_all(ffi::STDOUT_FILENO, &seq);
            self.drawn_cols = cols;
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

fn main() {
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
        let rc = unsafe { ffi::poll(pfds.as_mut_ptr(), 2, 100) };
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
            overlay.clear();
            write_all(ffi::STDOUT_FILENO, &buf[..n as usize]);
            overlay.draw(&ime);
        }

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
            let events = parse_stdin_events(&buf[..n as usize]);
            let mut forwarded = false;
            for ev in events {
                let action = ime.handle_key(ev);
                if !action.forward_to_pty.is_empty() {
                    overlay.clear();
                    write_all(master, &action.forward_to_pty);
                    forwarded = true;
                }
            }
            if !forwarded {
                overlay.draw(&ime);
            }
        }

        if (pfds[1].revents & (ffi::POLLHUP | ffi::POLLERR)) != 0 {
            break;
        }

        let mut status: c_int = 0;
        let w = unsafe { ffi::waitpid(pid, &mut status, ffi::WNOHANG) };
        if w == pid {
            overlay.clear();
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

    overlay.clear();
    drop(_raw_guard);
    unsafe { ffi::close(master) };

    let mut status: c_int = 0;
    let w = unsafe { ffi::waitpid(pid, &mut status, 0) };
    if w == pid && ffi::wifexited(status) {
        std::process::exit(ffi::wexitstatus(status));
    }
    std::process::exit(0);
}
