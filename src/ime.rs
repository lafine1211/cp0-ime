use crate::anthy::{AnthyEngine, Segment};
use crate::romaji::{display_width, katakana_to_hiragana, KanaMode, RomajiBuffer};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KeyEvent {
    Ctrl(u8),
    Esc,
    Enter,
    Backspace,
    Tab,
    Up,
    Down,
    Right,
    Left,
    Char(char),
    Raw(Vec<u8>),
}

enum State {
    Direct,
    JapaneseIdle,
    Composing,
    Converting {
        hiragana: String,
        segments: Vec<Segment>,
        active_seg: usize,
    },
}

pub struct ImeAction {
    pub forward_to_pty: Vec<u8>,
}

pub struct Ime {
    state: State,
    mode: KanaMode,
    buf: RomajiBuffer,
    anthy: AnthyEngine,
    bs_barrier_until: Option<Instant>,
}

impl Ime {
    pub fn new() -> Self {
        Self {
            state: State::Direct,
            mode: KanaMode::Hiragana,
            buf: RomajiBuffer::new(),
            anthy: AnthyEngine::new(),
            bs_barrier_until: None,
        }
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> ImeAction {
        // Ctrl+J (0x0a): toggle Japanese input ON/OFF
        if key == KeyEvent::Ctrl(0x0a) {
            return self.toggle_ime();
        }

        match &mut self.state {
            State::Direct => ImeAction {
                forward_to_pty: key_to_bytes(&key),
            },
            State::JapaneseIdle => self.handle_idle(key),
            State::Composing => self.handle_composing(key),
            State::Converting { .. } => self.handle_converting(key),
        }
    }

    fn toggle_ime(&mut self) -> ImeAction {
        match &self.state {
            State::Direct => {
                self.state = State::JapaneseIdle;
                ImeAction {
                    forward_to_pty: Vec::new(),
                }
            }
            State::JapaneseIdle => {
                self.state = State::Direct;
                ImeAction {
                    forward_to_pty: Vec::new(),
                }
            }
            State::Composing => {
                let committed = self.buf.flush(self.mode);
                self.state = State::Direct;
                ImeAction {
                    forward_to_pty: committed.into_bytes(),
                }
            }
            State::Converting { segments, .. } => {
                let committed = join_segments(segments);
                self.anthy.commit(segments);
                self.state = State::Direct;
                ImeAction {
                    forward_to_pty: committed.into_bytes(),
                }
            }
        }
    }

    fn handle_idle(&mut self, key: KeyEvent) -> ImeAction {
        if key == KeyEvent::Backspace {
            if let Some(until) = self.bs_barrier_until {
                if Instant::now() < until {
                    self.bs_barrier_until = Some(Instant::now() + Duration::from_millis(250));
                    return ImeAction {
                        forward_to_pty: Vec::new(),
                    };
                }
            }
            self.bs_barrier_until = None;
            return ImeAction {
                forward_to_pty: key_to_bytes(&key),
            };
        }

        self.bs_barrier_until = None;

        if key == KeyEvent::Ctrl(0x0b) {
            self.mode = self.mode.toggle();
            return ImeAction {
                forward_to_pty: Vec::new(),
            };
        }

        if let KeyEvent::Char(ch) = key {
            if is_composing_trigger(ch) {
                self.buf.clear();
                self.buf.push(ch, self.mode);
                self.state = State::Composing;
                return ImeAction {
                    forward_to_pty: Vec::new(),
                };
            }
        }

        ImeAction {
            forward_to_pty: key_to_bytes(&key),
        }
    }

    fn handle_composing(&mut self, key: KeyEvent) -> ImeAction {
        match key {
            KeyEvent::Ctrl(0x0b) => {
                self.mode = self.mode.toggle();
                self.buf.toggle_mode(self.mode);
                ImeAction {
                    forward_to_pty: Vec::new(),
                }
            }
            KeyEvent::Char(' ') => {
                let text = self.buf.flush(self.mode);
                if text.is_empty() {
                    self.state = State::JapaneseIdle;
                    return ImeAction {
                        forward_to_pty: b" ".to_vec(),
                    };
                }
                let hira = katakana_to_hiragana(&text);
                let segments = self.anthy.convert(&hira);
                self.state = State::Converting {
                    hiragana: hira,
                    segments,
                    active_seg: 0,
                };
                ImeAction {
                    forward_to_pty: Vec::new(),
                }
            }
            KeyEvent::Enter => {
                let committed = self.buf.flush(self.mode);
                self.state = State::JapaneseIdle;
                ImeAction {
                    forward_to_pty: committed.into_bytes(),
                }
            }
            KeyEvent::Backspace => {
                self.buf.backspace();
                if self.buf.is_empty() {
                    self.state = State::JapaneseIdle;
                    self.bs_barrier_until = Some(Instant::now() + Duration::from_millis(450));
                }
                ImeAction {
                    forward_to_pty: Vec::new(),
                }
            }
            KeyEvent::Esc | KeyEvent::Ctrl(0x07) => {
                self.buf.clear();
                self.state = State::JapaneseIdle;
                ImeAction {
                    forward_to_pty: Vec::new(),
                }
            }
            KeyEvent::Char(ch) if ch.is_ascii_graphic() => {
                self.buf.push(ch, self.mode);
                ImeAction {
                    forward_to_pty: Vec::new(),
                }
            }
            other => {
                let mut out = self.buf.flush(self.mode).into_bytes();
                self.state = State::JapaneseIdle;
                out.extend_from_slice(&key_to_bytes(&other));
                ImeAction {
                    forward_to_pty: out,
                }
            }
        }
    }

    fn handle_converting(&mut self, key: KeyEvent) -> ImeAction {
        let State::Converting {
            hiragana,
            segments,
            active_seg,
        } = &mut self.state
        else {
            unreachable!();
        };

        match key {
            KeyEvent::Char(' ') | KeyEvent::Down | KeyEvent::Ctrl(0x0e) => {
                if let Some(seg) = segments.get_mut(*active_seg) {
                    if !seg.candidates.is_empty() {
                        seg.selected = (seg.selected + 1) % seg.candidates.len();
                    }
                }
                ImeAction {
                    forward_to_pty: Vec::new(),
                }
            }
            KeyEvent::Up | KeyEvent::Ctrl(0x10) => {
                if let Some(seg) = segments.get_mut(*active_seg) {
                    if !seg.candidates.is_empty() {
                        seg.selected = if seg.selected == 0 {
                            seg.candidates.len() - 1
                        } else {
                            seg.selected - 1
                        };
                    }
                }
                ImeAction {
                    forward_to_pty: Vec::new(),
                }
            }
            KeyEvent::Right | KeyEvent::Ctrl(0x06) => {
                if !segments.is_empty() && *active_seg + 1 < segments.len() {
                    *active_seg += 1;
                }
                ImeAction {
                    forward_to_pty: Vec::new(),
                }
            }
            KeyEvent::Left | KeyEvent::Ctrl(0x02) => {
                if *active_seg > 0 {
                    *active_seg -= 1;
                }
                ImeAction {
                    forward_to_pty: Vec::new(),
                }
            }
            KeyEvent::Tab | KeyEvent::Char('>') => {
                let new_segs = self.anthy.resize_segment(*active_seg, 1);
                if !new_segs.is_empty() {
                    *segments = new_segs;
                    if *active_seg >= segments.len() {
                        *active_seg = segments.len() - 1;
                    }
                }
                ImeAction {
                    forward_to_pty: Vec::new(),
                }
            }
            KeyEvent::Char('<') => {
                let new_segs = self.anthy.resize_segment(*active_seg, -1);
                if !new_segs.is_empty() {
                    *segments = new_segs;
                    if *active_seg >= segments.len() {
                        *active_seg = segments.len() - 1;
                    }
                }
                ImeAction {
                    forward_to_pty: Vec::new(),
                }
            }
            KeyEvent::Enter => {
                let committed = join_segments(segments);
                self.anthy.commit(segments);
                self.state = State::JapaneseIdle;
                ImeAction {
                    forward_to_pty: committed.into_bytes(),
                }
            }
            KeyEvent::Esc | KeyEvent::Backspace | KeyEvent::Ctrl(0x07) => {
                let hira = std::mem::take(hiragana);
                self.buf.clear();
                self.buf.kana = match self.mode {
                    KanaMode::Hiragana => hira,
                    KanaMode::Katakana => crate::romaji::hiragana_to_katakana(&hira),
                };
                self.state = State::Composing;
                ImeAction {
                    forward_to_pty: Vec::new(),
                }
            }
            KeyEvent::Char(ch) if is_composing_trigger(ch) => {
                let committed = join_segments(segments);
                self.anthy.commit(segments);
                self.buf.clear();
                self.buf.push(ch, self.mode);
                self.state = State::Composing;
                ImeAction {
                    forward_to_pty: committed.into_bytes(),
                }
            }
            other => {
                let mut out = join_segments(segments).into_bytes();
                self.anthy.commit(segments);
                self.state = State::JapaneseIdle;
                out.extend_from_slice(&key_to_bytes(&other));
                ImeAction {
                    forward_to_pty: out,
                }
            }
        }
    }

    /// Returns `(ansi_rendered, visible_column_width)`.
    /// Returns `("", 0)` when in Direct mode.
    pub fn render_overlay(&self) -> (String, usize) {
        match &self.state {
            State::Direct => (String::new(), 0),
            State::JapaneseIdle => {
                let badge = self.mode.badge();
                let bg = match self.mode {
                    KanaMode::Hiragana => "44;97",
                    KanaMode::Katakana => "45;97",
                };
                let ansi = format!("\x1b[{bg}m[{badge}]\x1b[0m");
                (ansi, 2 + display_width(badge))
            }
            State::Composing => {
                let disp = self.buf.display();
                let ansi = format!("\x1b[36m[\x1b[4m{disp}\x1b[24m]\x1b[0m");
                (ansi, 2 + display_width(&disp))
            }
            State::Converting {
                segments,
                active_seg,
                ..
            } => {
                let mut ansi = String::from("\x1b[33m[\x1b[0m");
                let mut cols = 2usize;
                for (i, seg) in segments.iter().enumerate() {
                    let cur = seg.current();
                    cols += display_width(cur);
                    if i == *active_seg {
                        ansi.push_str("\x1b[7m");
                        ansi.push_str(cur);
                        ansi.push_str("\x1b[0m");
                    } else {
                        ansi.push_str("\x1b[4m");
                        ansi.push_str(cur);
                        ansi.push_str("\x1b[0m");
                    }
                }
                if let Some(seg) = segments.get(*active_seg) {
                    if seg.candidates.len() > 1 {
                        let counter = format!("({}/{})", seg.selected + 1, seg.candidates.len());
                        cols += display_width(&counter);
                        ansi.push_str(&counter);
                    }
                }
                ansi.push_str("\x1b[33m]\x1b[0m");
                (ansi, cols)
            }
        }
    }
}

fn is_composing_trigger(ch: char) -> bool {
    ch.is_ascii_alphabetic() || matches!(ch, ',' | '.' | '-' | '[' | ']' | '/')
}

fn join_segments(segments: &[Segment]) -> String {
    let mut s = String::new();
    for seg in segments {
        s.push_str(seg.current());
    }
    s
}

fn key_to_bytes(key: &KeyEvent) -> Vec<u8> {
    match key {
        KeyEvent::Ctrl(b) => vec![*b],
        KeyEvent::Esc => vec![0x1b],
        KeyEvent::Enter => vec![b'\r'],
        KeyEvent::Backspace => vec![0x7f],
        KeyEvent::Tab => vec![b'\t'],
        KeyEvent::Up => b"\x1b[A".to_vec(),
        KeyEvent::Down => b"\x1b[B".to_vec(),
        KeyEvent::Right => b"\x1b[C".to_vec(),
        KeyEvent::Left => b"\x1b[D".to_vec(),
        KeyEvent::Char(c) => {
            let mut buf = [0u8; 4];
            c.encode_utf8(&mut buf).as_bytes().to_vec()
        }
        KeyEvent::Raw(bytes) => bytes.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_backspace_barrier_prevents_overshoot() {
        let mut ime = Ime::new();
        // Enter Japanese mode and type 'a' -> 'あ'
        assert!(ime.handle_key(KeyEvent::Ctrl(0x0a)).forward_to_pty.is_empty());
        assert!(ime.handle_key(KeyEvent::Char('a')).forward_to_pty.is_empty());

        // Press Backspace 5 times rapidly: none should leak 0x7f to PTY
        for _ in 0..5 {
            let act = ime.handle_key(KeyEvent::Backspace);
            assert!(act.forward_to_pty.is_empty(), "leaked backspace to PTY");
        }

        // After another non-BS key clears barrier, Backspace forwards 0x7f
        assert_eq!(
            ime.handle_key(KeyEvent::Char(' ')).forward_to_pty,
            b" ".to_vec()
        );
        assert_eq!(
            ime.handle_key(KeyEvent::Backspace).forward_to_pty,
            vec![0x7f]
        );
    }
}
