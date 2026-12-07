use crate::ffi;
use std::ffi::{c_char, c_int, c_void, CStr, CString};

const ANTHY_UTF8_ENCODING: c_int = 2;
const NTH_UNCONVERTED: c_int = -1;

#[repr(C)]
struct AnthyConvStat {
    nr_segment: c_int,
}

#[repr(C)]
struct AnthySegmentStat {
    nr_candidate: c_int,
    seg_len: c_int,
}

#[derive(Clone, Debug)]
pub struct Segment {
    pub candidates: Vec<String>,
    pub selected: usize,
}

impl Segment {
    pub fn current(&self) -> &str {
        self.candidates
            .get(self.selected)
            .map(String::as_str)
            .unwrap_or("")
    }
}

struct AnthyApi {
    handle: *mut c_void,
    init: unsafe extern "C" fn() -> c_int,
    quit: unsafe extern "C" fn(),
    create_context: unsafe extern "C" fn() -> *mut c_void,
    release_context: unsafe extern "C" fn(*mut c_void),
    context_set_encoding: unsafe extern "C" fn(*mut c_void, c_int) -> c_int,
    set_string: unsafe extern "C" fn(*mut c_void, *const c_char) -> c_int,
    get_stat: unsafe extern "C" fn(*mut c_void, *mut AnthyConvStat) -> c_int,
    get_segment_stat: unsafe extern "C" fn(*mut c_void, c_int, *mut AnthySegmentStat) -> c_int,
    get_segment: unsafe extern "C" fn(*mut c_void, c_int, c_int, *mut c_char, c_int) -> c_int,
    resize_segment: unsafe extern "C" fn(*mut c_void, c_int, c_int),
    commit_segment: unsafe extern "C" fn(*mut c_void, c_int, c_int) -> c_int,
}

unsafe fn load_sym<T>(handle: *mut c_void, name: &[u8]) -> Result<T, String> {
    let ptr = ffi::dlsym(handle, name.as_ptr() as *const c_char);
    if ptr.is_null() {
        let s = CStr::from_bytes_with_nul(name)
            .map(|c| c.to_string_lossy().into_owned())
            .unwrap_or_else(|_| "unknown".to_string());
        return Err(format!("dlsym failed for {s}"));
    }
    Ok(std::mem::transmute_copy(&ptr))
}

impl AnthyApi {
    fn load() -> Result<Self, String> {
        let paths = [
            b"/usr/lib/aarch64-linux-gnu/libanthy.so.1\0".as_slice(),
            b"libanthy.so.1\0".as_slice(),
        ];
        let mut handle = std::ptr::null_mut();
        for p in paths {
            // SAFETY: p is NUL-terminated
            handle = unsafe { ffi::dlopen(p.as_ptr() as *const c_char, ffi::RTLD_LAZY) };
            if !handle.is_null() {
                break;
            }
        }
        if handle.is_null() {
            return Err("libanthy.so.1 not found".to_string());
        }

        // SAFETY: symbols are standard libanthy C API functions
        unsafe {
            Ok(Self {
                handle,
                init: load_sym(handle, b"anthy_init\0")?,
                quit: load_sym(handle, b"anthy_quit\0")?,
                create_context: load_sym(handle, b"anthy_create_context\0")?,
                release_context: load_sym(handle, b"anthy_release_context\0")?,
                context_set_encoding: load_sym(handle, b"anthy_context_set_encoding\0")?,
                set_string: load_sym(handle, b"anthy_set_string\0")?,
                get_stat: load_sym(handle, b"anthy_get_stat\0")?,
                get_segment_stat: load_sym(handle, b"anthy_get_segment_stat\0")?,
                get_segment: load_sym(handle, b"anthy_get_segment\0")?,
                resize_segment: load_sym(handle, b"anthy_resize_segment\0")?,
                commit_segment: load_sym(handle, b"anthy_commit_segment\0")?,
            })
        }
    }
}

pub struct AnthyEngine {
    inner: Option<AnthyInner>,
}

struct AnthyInner {
    api: AnthyApi,
    ctx: *mut c_void,
}

impl AnthyEngine {
    /// Initializes libanthy dynamically. Falls back to no-op if unavailable.
    pub fn new() -> Self {
        let inner = (|| -> Result<AnthyInner, String> {
            let api = AnthyApi::load()?;
            // SAFETY: libanthy loaded successfully
            let rc = unsafe { (api.init)() };
            if rc != 0 {
                unsafe { ffi::dlclose(api.handle) };
                return Err("anthy_init failed".to_string());
            }
            let ctx = unsafe { (api.create_context)() };
            if ctx.is_null() {
                unsafe {
                    (api.quit)();
                    ffi::dlclose(api.handle);
                }
                return Err("anthy_create_context failed".to_string());
            }
            unsafe {
                (api.context_set_encoding)(ctx, ANTHY_UTF8_ENCODING);
            }
            Ok(AnthyInner { api, ctx })
        })();

        Self { inner: inner.ok() }
    }

    pub fn convert(&mut self, hiragana: &str) -> Vec<Segment> {
        let Some(inner) = self.inner.as_mut() else {
            return vec![Segment {
                candidates: vec![hiragana.to_string()],
                selected: 0,
            }];
        };

        let Ok(c_str) = CString::new(hiragana) else {
            return vec![Segment {
                candidates: vec![hiragana.to_string()],
                selected: 0,
            }];
        };

        // SAFETY: ctx and c_str are valid
        let rc = unsafe { (inner.api.set_string)(inner.ctx, c_str.as_ptr()) };
        if rc != 0 {
            return vec![Segment {
                candidates: vec![hiragana.to_string()],
                selected: 0,
            }];
        }

        let segments = Self::read_segments(inner);
        if segments.is_empty() {
            vec![Segment {
                candidates: vec![hiragana.to_string()],
                selected: 0,
            }]
        } else {
            segments
        }
    }

    pub fn resize_segment(&mut self, seg_idx: usize, delta: i32) -> Vec<Segment> {
        let Some(inner) = self.inner.as_mut() else {
            return Vec::new();
        };
        // SAFETY: ctx is valid
        unsafe {
            (inner.api.resize_segment)(inner.ctx, seg_idx as c_int, delta as c_int);
        }
        Self::read_segments(inner)
    }

    pub fn commit(&mut self, segments: &[Segment]) {
        let Some(inner) = self.inner.as_mut() else {
            return;
        };
        for (idx, seg) in segments.iter().enumerate() {
            // SAFETY: ctx is valid
            unsafe {
                (inner.api.commit_segment)(inner.ctx, idx as c_int, seg.selected as c_int);
            }
        }
    }

    fn read_segments(inner: &AnthyInner) -> Vec<Segment> {
        let mut stat = AnthyConvStat { nr_segment: 0 };
        // SAFETY: ctx and stat pointer are valid
        if unsafe { (inner.api.get_stat)(inner.ctx, &mut stat) } != 0 || stat.nr_segment <= 0 {
            return Vec::new();
        }

        let mut result = Vec::with_capacity(stat.nr_segment as usize);
        let mut buf = [0u8; 512];

        for seg_idx in 0..stat.nr_segment {
            let mut seg_stat = AnthySegmentStat {
                nr_candidate: 0,
                seg_len: 0,
            };
            // SAFETY: ctx and seg_stat pointer are valid
            if unsafe { (inner.api.get_segment_stat)(inner.ctx, seg_idx, &mut seg_stat) } != 0 {
                continue;
            }
            let mut candidates = Vec::new();
            let max_cand = seg_stat.nr_candidate.clamp(1, 64);
            for cand_idx in 0..max_cand {
                // SAFETY: buf is 512 bytes
                let len = unsafe {
                    (inner.api.get_segment)(
                        inner.ctx,
                        seg_idx,
                        cand_idx,
                        buf.as_mut_ptr() as *mut c_char,
                        buf.len() as c_int,
                    )
                };
                if len > 0 {
                    let s = unsafe { CStr::from_ptr(buf.as_ptr() as *const c_char) }
                        .to_string_lossy()
                        .into_owned();
                    if !s.is_empty() && !candidates.contains(&s) {
                        candidates.push(s);
                    }
                }
            }
            // Also include unconverted hiragana as a fallback candidate if not already present
            let len = unsafe {
                (inner.api.get_segment)(
                    inner.ctx,
                    seg_idx,
                    NTH_UNCONVERTED,
                    buf.as_mut_ptr() as *mut c_char,
                    buf.len() as c_int,
                )
            };
            if len > 0 {
                let s = unsafe { CStr::from_ptr(buf.as_ptr() as *const c_char) }
                    .to_string_lossy()
                    .into_owned();
                if !s.is_empty() && !candidates.contains(&s) {
                    candidates.push(s);
                }
            }
            if !candidates.is_empty() {
                result.push(Segment {
                    candidates,
                    selected: 0,
                });
            }
        }
        result
    }
}

impl Drop for AnthyInner {
    fn drop(&mut self) {
        // SAFETY: ctx and api were initialized in AnthyEngine::new
        unsafe {
            (self.api.release_context)(self.ctx);
            (self.api.quit)();
            ffi::dlclose(self.api.handle);
        }
    }
}
