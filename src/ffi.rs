#![allow(non_camel_case_types)]

use std::ffi::{c_char, c_int, c_uint, c_ulong, c_void};

pub type tcflag_t = c_uint;
pub type cc_t = u8;
pub type speed_t = c_uint;
pub type pid_t = c_int;
pub type nfds_t = c_ulong;

pub const STDIN_FILENO: c_int = 0;
pub const STDOUT_FILENO: c_int = 1;
pub const STDERR_FILENO: c_int = 2;

pub const TCSANOW: c_int = 0;
pub const TIOCSCTTY: c_ulong = 0x540E;
pub const TIOCGWINSZ: c_ulong = 0x5413;
pub const TIOCSWINSZ: c_ulong = 0x5414;

pub const POLLIN: i16 = 0x0001;
pub const POLLERR: i16 = 0x0008;
pub const POLLHUP: i16 = 0x0010;

pub const RTLD_LAZY: c_int = 1;
pub const SIGWINCH: c_int = 28;
pub const WNOHANG: c_int = 1;
pub const IUTF8: tcflag_t = 0x4000;

/// aarch64 Linux struct termios (60 bytes)
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Termios {
    pub c_iflag: tcflag_t,
    pub c_oflag: tcflag_t,
    pub c_cflag: tcflag_t,
    pub c_lflag: tcflag_t,
    pub c_line: cc_t,
    pub c_cc: [cc_t; 32],
    pub c_ispeed: speed_t,
    pub c_ospeed: speed_t,
}

impl Default for Termios {
    fn default() -> Self {
        // SAFETY: zero-initialized Termios is valid before tcgetattr fills it
        unsafe { std::mem::zeroed() }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Winsize {
    pub ws_row: u16,
    pub ws_col: u16,
    pub ws_xpixel: u16,
    pub ws_ypixel: u16,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct PollFd {
    pub fd: c_int,
    pub events: i16,
    pub revents: i16,
}

#[link(name = "util")]
extern "C" {
    pub fn openpty(
        amaster: *mut c_int,
        aslave: *mut c_int,
        name: *mut c_char,
        termp: *const Termios,
        winp: *const Winsize,
    ) -> c_int;
}

#[link(name = "dl")]
extern "C" {
    pub fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
    pub fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    pub fn dlclose(handle: *mut c_void) -> c_int;
}

extern "C" {
    pub fn fork() -> pid_t;
    pub fn setsid() -> pid_t;
    pub fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
    pub fn dup2(oldfd: c_int, newfd: c_int) -> c_int;
    pub fn close(fd: c_int) -> c_int;
    pub fn execvp(file: *const c_char, argv: *const *const c_char) -> c_int;
    pub fn _exit(status: c_int) -> !;
    pub fn waitpid(pid: pid_t, status: *mut c_int, options: c_int) -> pid_t;
    pub fn tcgetattr(fd: c_int, termios_p: *mut Termios) -> c_int;
    pub fn tcsetattr(fd: c_int, optional_actions: c_int, termios_p: *const Termios) -> c_int;
    pub fn cfmakeraw(termios_p: *mut Termios);
    pub fn poll(fds: *mut PollFd, nfds: nfds_t, timeout: c_int) -> c_int;
    pub fn read(fd: c_int, buf: *mut c_void, count: usize) -> isize;
    pub fn write(fd: c_int, buf: *const c_void, count: usize) -> isize;
    pub fn signal(signum: c_int, handler: extern "C" fn(c_int)) -> usize;
}

pub fn wifexited(status: c_int) -> bool {
    (status & 0x7f) == 0
}

pub fn wexitstatus(status: c_int) -> c_int {
    (status >> 8) & 0xff
}

pub fn wtermsig(status: c_int) -> c_int {
    status & 0x7f
}
