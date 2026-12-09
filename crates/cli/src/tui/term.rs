use super::*;

#[derive(Clone, Eq, PartialEq, Debug)]
pub(super) enum InputEvent {
    Up,
    Down,
    Left,
    Right,
    ShiftUp,
    ShiftDown,
    ShiftLeft,
    ShiftRight,
    ShiftHome,
    ShiftEnd,
    AltUp,
    AltDown,
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    TabKey,
    Backspace,
    Delete,
    F1,
    F2,
    F3,
    F4,
    ShiftF4,
    F5,
    F6,
    ShiftF6,
    F7,
    F8,
    ShiftF8,
    F9,
    F10,
    Esc,
    Char(char),
    // Bracketed Paste wird nur vom Unix-Terminal-Parser erzeugt
    #[cfg_attr(windows, allow(dead_code))]
    Paste(String),
    CtrlA,
    CtrlC,
    CtrlF,
    CtrlO,
    CtrlQ,
    CtrlR,
    CtrlS,
    CtrlV,
    CtrlX,
    CtrlY,
    CtrlZ,
    CtrlBackslash,
    MouseClick {
        col: usize,
        row: usize,
    },
    MouseWheelUp,
    MouseWheelDown,
}

/// RAII-Guard für Raw Mode, Alternate Screen, SGR-Maus & Bracketed Paste – stellt das Terminal garantiert wieder her.
#[cfg(unix)]
pub(super) struct RawTerminalGuard {
    orig: libc::termios,
}

#[cfg(unix)]
impl RawTerminalGuard {
    pub(super) fn enter() -> Result<Self, String> {
        unsafe {
            if libc::isatty(libc::STDIN_FILENO) == 0 || libc::isatty(libc::STDOUT_FILENO) == 0 {
                return Err("Interaktive TUI benötigt ein echtes Terminal (TTY).".into());
            }
            let mut orig = std::mem::MaybeUninit::<libc::termios>::zeroed();
            if libc::tcgetattr(libc::STDIN_FILENO, orig.as_mut_ptr()) != 0 {
                return Err("tcgetattr fehlgeschlagen".into());
            }
            let orig = orig.assume_init();
            let mut raw = orig;
            raw.c_iflag &= !(libc::IXON | libc::ICRNL | libc::BRKINT | libc::INPCK | libc::ISTRIP);
            raw.c_lflag &= !(libc::ECHO | libc::ICANON | libc::ISIG | libc::IEXTEN);
            raw.c_cflag |= libc::CS8;
            raw.c_cc[libc::VMIN] = 1;
            raw.c_cc[libc::VTIME] = 0;
            if libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &raw) != 0 {
                return Err("tcsetattr fehlgeschlagen".into());
            }
            let mut out = io::stdout();
            // Alternate Screen + Cursor verstecken + SGR Mouse + Bracketed Paste aktivieren
            let _ = out
                .write_all(b"\x1b[?1049h\x1b[?25l\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[2J\x1b[H");
            let _ = out.flush();
            Ok(Self { orig })
        }
    }

    /// Pausiert Raw-Mode & Alternate-Screen sauber, führt eine Shell-Aktion aus (`!` / `Strg+O`)
    /// und stellt die TUI anschließend vollständig wieder her.
    pub(super) fn suspend_and_run<F: FnOnce()>(&self, f: F) {
        unsafe {
            let mut out = io::stdout();
            let _ = out.write_all(b"\x1b[?2004l\x1b[?1006l\x1b[?1000l\x1b[0m\x1b[?25h\x1b[?1049l");
            let _ = out.flush();
            let _ = libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &self.orig);
        }
        f();
        unsafe {
            let mut raw = self.orig;
            raw.c_iflag &= !(libc::IXON | libc::ICRNL | libc::BRKINT | libc::INPCK | libc::ISTRIP);
            raw.c_lflag &= !(libc::ECHO | libc::ICANON | libc::ISIG | libc::IEXTEN);
            raw.c_cflag |= libc::CS8;
            raw.c_cc[libc::VMIN] = 1;
            raw.c_cc[libc::VTIME] = 0;
            let _ = libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &raw);
            let mut out = io::stdout();
            let _ = out
                .write_all(b"\x1b[?1049h\x1b[?25l\x1b[?1000h\x1b[?1006h\x1b[?2004h\x1b[2J\x1b[H");
            let _ = out.flush();
        }
    }
}

#[cfg(unix)]
impl Drop for RawTerminalGuard {
    fn drop(&mut self) {
        unsafe {
            let mut out = io::stdout();
            let _ = out.write_all(b"\x1b[?2004l\x1b[?1006l\x1b[?1000l\x1b[0m\x1b[?25h\x1b[?1049l");
            let _ = out.flush();
            let _ = libc::tcsetattr(libc::STDIN_FILENO, libc::TCSAFLUSH, &self.orig);
        }
    }
}

#[cfg(unix)]
pub(super) fn terminal_size() -> (usize, usize) {
    unsafe {
        let mut ws = std::mem::MaybeUninit::<libc::winsize>::zeroed();
        if libc::ioctl(libc::STDOUT_FILENO, libc::TIOCGWINSZ, ws.as_mut_ptr()) == 0 {
            let ws = ws.assume_init();
            let cols = (ws.ws_col as usize).max(60);
            let rows = (ws.ws_row as usize).max(14);
            return (cols, rows);
        }
    }
    (100, 30)
}

/// Direkter, ungepufferter Kernel-Read auf STDIN_FILENO (kein `BufReader`-Konflikt mit `poll`!).
#[cfg(unix)]
fn read_raw_byte() -> Option<u8> {
    let mut b = 0u8;
    loop {
        let rc = unsafe {
            libc::read(
                libc::STDIN_FILENO,
                (&mut b as *mut u8) as *mut libc::c_void,
                1,
            )
        };
        if rc == 1 {
            return Some(b);
        }
        if rc == 0 {
            return None;
        }
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        return None;
    }
}

#[cfg(unix)]
fn poll_stdin(timeout_ms: i32) -> bool {
    let mut pfd = libc::pollfd {
        fd: libc::STDIN_FILENO,
        events: libc::POLLIN,
        revents: 0,
    };
    let rc = unsafe { libc::poll(&mut pfd, 1, timeout_ms) };
    rc > 0 && (pfd.revents & libc::POLLIN) != 0
}

#[cfg(unix)]
fn read_bracketed_paste() -> Option<String> {
    let mut bytes = Vec::with_capacity(256);
    let end_marker = b"\x1b[201~";
    while bytes.len() < 1024 * 1024 {
        bytes.push(read_raw_byte()?);
        if bytes.ends_with(end_marker) {
            let new_len = bytes.len() - end_marker.len();
            bytes.truncate(new_len);
            break;
        }
    }
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

// =========================================================================
// Zero-Dependency Windows Console Backend (Win32 VT100 + ReadConsoleInputW)
// =========================================================================
#[cfg(windows)]
mod win32_con {
    use core::ffi::c_void;

    pub const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
    pub const STD_OUTPUT_HANDLE: u32 = (-11i32) as u32;
    pub const ENABLE_PROCESSED_INPUT: u32 = 0x0001;
    pub const ENABLE_LINE_INPUT: u32 = 0x0002;
    pub const ENABLE_ECHO_INPUT: u32 = 0x0004;
    pub const ENABLE_WINDOW_INPUT: u32 = 0x0008;
    pub const ENABLE_MOUSE_INPUT: u32 = 0x0010;
    pub const ENABLE_QUICK_EDIT_MODE: u32 = 0x0040;
    pub const ENABLE_EXTENDED_FLAGS: u32 = 0x0080;
    pub const ENABLE_PROCESSED_OUTPUT: u32 = 0x0001;
    pub const ENABLE_VIRTUAL_TERMINAL_PROCESSING: u32 = 0x0004;
    pub const CP_UTF8: u32 = 65001;
    pub const KEY_EVENT: u16 = 0x0001;
    pub const MOUSE_EVENT: u16 = 0x0002;
    pub const RIGHT_ALT_PRESSED: u32 = 0x0001;
    pub const LEFT_ALT_PRESSED: u32 = 0x0002;
    pub const RIGHT_CTRL_PRESSED: u32 = 0x0004;
    pub const LEFT_CTRL_PRESSED: u32 = 0x0008;
    pub const SHIFT_PRESSED: u32 = 0x0010;
    pub const FROM_LEFT_1ST_BUTTON_PRESSED: u32 = 0x0001;
    pub const MOUSE_WHEELED: u32 = 0x0004;

    #[repr(C)]
    #[derive(Copy, Clone, Default)]
    pub struct Coord {
        pub x: i16,
        pub y: i16,
    }

    #[repr(C)]
    #[derive(Copy, Clone, Default)]
    pub struct SmallRect {
        pub left: i16,
        pub top: i16,
        pub right: i16,
        pub bottom: i16,
    }

    #[repr(C)]
    #[derive(Copy, Clone, Default)]
    pub struct ConsoleScreenBufferInfo {
        pub size: Coord,
        pub cursor_pos: Coord,
        pub attrs: u16,
        pub window: SmallRect,
        pub max_window_size: Coord,
    }

    #[repr(C)]
    #[derive(Copy, Clone)]
    pub struct KeyEventRecord {
        pub key_down: i32,
        pub repeat_count: u16,
        pub vk_code: u16,
        pub scan_code: u16,
        pub u_char: u16,
        pub control_key_state: u32,
    }

    #[repr(C)]
    #[derive(Copy, Clone)]
    pub struct MouseEventRecord {
        pub pos: Coord,
        pub button_state: u32,
        pub control_key_state: u32,
        pub event_flags: u32,
    }

    #[repr(C)]
    #[derive(Copy, Clone)]
    pub union InputEventUnion {
        pub key: KeyEventRecord,
        pub mouse: MouseEventRecord,
        pub _pad: [u32; 4],
    }

    #[repr(C)]
    #[derive(Copy, Clone)]
    pub struct InputRecord {
        pub event_type: u16,
        pub _pad: u16,
        pub event: InputEventUnion,
    }

    #[link(name = "kernel32")]
    extern "system" {
        pub fn GetStdHandle(n_std_handle: u32) -> *mut c_void;
        pub fn GetConsoleMode(h_console_handle: *mut c_void, lp_mode: *mut u32) -> i32;
        pub fn SetConsoleMode(h_console_handle: *mut c_void, dw_mode: u32) -> i32;
        pub fn GetConsoleOutputCP() -> u32;
        pub fn SetConsoleOutputCP(w_code_page_id: u32) -> i32;
        pub fn GetConsoleCP() -> u32;
        pub fn SetConsoleCP(w_code_page_id: u32) -> i32;
        pub fn GetConsoleScreenBufferInfo(
            h_console_output: *mut c_void,
            lp_console_screen_buffer_info: *mut ConsoleScreenBufferInfo,
        ) -> i32;
        pub fn ReadConsoleInputW(
            h_console_input: *mut c_void,
            lp_buffer: *mut InputRecord,
            n_length: u32,
            lp_number_of_events_read: *mut u32,
        ) -> i32;
    }
}

#[cfg(windows)]
pub(super) struct RawTerminalGuard {
    h_in: *mut core::ffi::c_void,
    h_out: *mut core::ffi::c_void,
    orig_in: u32,
    orig_out: u32,
    orig_in_cp: u32,
    orig_out_cp: u32,
}

#[cfg(windows)]
impl RawTerminalGuard {
    pub(super) fn enter() -> Result<Self, String> {
        use win32_con::*;
        unsafe {
            let h_in = GetStdHandle(STD_INPUT_HANDLE);
            let h_out = GetStdHandle(STD_OUTPUT_HANDLE);
            let mut orig_in = 0u32;
            let mut orig_out = 0u32;
            if GetConsoleMode(h_in, &mut orig_in) == 0 || GetConsoleMode(h_out, &mut orig_out) == 0
            {
                return Err("Interaktive TUI benötigt ein echtes Windows-Terminal/Konsole.".into());
            }
            let orig_in_cp = GetConsoleCP();
            let orig_out_cp = GetConsoleOutputCP();
            let _ = SetConsoleCP(CP_UTF8);
            let _ = SetConsoleOutputCP(CP_UTF8);

            let raw_out = orig_out | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
            let _ = SetConsoleMode(h_out, raw_out);
            let raw_in = (orig_in
                & !(ENABLE_LINE_INPUT
                    | ENABLE_ECHO_INPUT
                    | ENABLE_PROCESSED_INPUT
                    | ENABLE_QUICK_EDIT_MODE))
                | ENABLE_WINDOW_INPUT
                | ENABLE_MOUSE_INPUT
                | ENABLE_EXTENDED_FLAGS;
            let _ = SetConsoleMode(h_in, raw_in);

            let mut out = io::stdout();
            let _ = out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H");
            let _ = out.flush();
            Ok(Self {
                h_in,
                h_out,
                orig_in,
                orig_out,
                orig_in_cp,
                orig_out_cp,
            })
        }
    }

    pub(super) fn suspend_and_run<F: FnOnce()>(&self, f: F) {
        use win32_con::*;
        unsafe {
            let mut out = io::stdout();
            let _ = out.write_all(b"\x1b[0m\x1b[?25h\x1b[?1049l");
            let _ = out.flush();
            let _ = SetConsoleMode(self.h_in, self.orig_in);
            let _ = SetConsoleMode(self.h_out, self.orig_out);
        }
        f();
        unsafe {
            let raw_out =
                self.orig_out | ENABLE_PROCESSED_OUTPUT | ENABLE_VIRTUAL_TERMINAL_PROCESSING;
            let _ = SetConsoleMode(self.h_out, raw_out);
            let raw_in = (self.orig_in
                & !(ENABLE_LINE_INPUT
                    | ENABLE_ECHO_INPUT
                    | ENABLE_PROCESSED_INPUT
                    | ENABLE_QUICK_EDIT_MODE))
                | ENABLE_WINDOW_INPUT
                | ENABLE_MOUSE_INPUT
                | ENABLE_EXTENDED_FLAGS;
            let _ = SetConsoleMode(self.h_in, raw_in);
            let mut out = io::stdout();
            let _ = out.write_all(b"\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H");
            let _ = out.flush();
        }
    }
}

#[cfg(windows)]
impl Drop for RawTerminalGuard {
    fn drop(&mut self) {
        use win32_con::*;
        unsafe {
            let mut out = io::stdout();
            let _ = out.write_all(b"\x1b[0m\x1b[?25h\x1b[?1049l");
            let _ = out.flush();
            let _ = SetConsoleMode(self.h_in, self.orig_in);
            let _ = SetConsoleMode(self.h_out, self.orig_out);
            if self.orig_in_cp != 0 {
                let _ = SetConsoleCP(self.orig_in_cp);
            }
            if self.orig_out_cp != 0 {
                let _ = SetConsoleOutputCP(self.orig_out_cp);
            }
        }
    }
}

#[cfg(windows)]
pub(super) fn terminal_size() -> (usize, usize) {
    use win32_con::*;
    unsafe {
        let h_out = GetStdHandle(STD_OUTPUT_HANDLE);
        let mut info = ConsoleScreenBufferInfo::default();
        if GetConsoleScreenBufferInfo(h_out, &mut info) != 0 {
            let cols = ((info.window.right - info.window.left + 1) as isize).max(60) as usize;
            let rows = ((info.window.bottom - info.window.top + 1) as isize).max(14) as usize;
            return (cols, rows);
        }
    }
    (100, 30)
}

#[cfg(windows)]
pub(super) fn read_event() -> Option<InputEvent> {
    use win32_con::*;
    let h_in = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
    let mut rec = InputRecord {
        event_type: 0,
        _pad: 0,
        event: InputEventUnion { _pad: [0; 4] },
    };
    let mut n_read = 0u32;
    loop {
        let ok = unsafe { ReadConsoleInputW(h_in, &mut rec, 1, &mut n_read) };
        if ok == 0 || n_read == 0 {
            return None;
        }
        if rec.event_type == MOUSE_EVENT {
            let m = unsafe { rec.event.mouse };
            if (m.event_flags & MOUSE_WHEELED) != 0 {
                let delta = ((m.button_state >> 16) as u16) as i16;
                if delta > 0 {
                    return Some(InputEvent::MouseWheelUp);
                } else if delta < 0 {
                    return Some(InputEvent::MouseWheelDown);
                }
            } else if m.event_flags == 0 && (m.button_state & FROM_LEFT_1ST_BUTTON_PRESSED) != 0 {
                let col = (m.pos.x.max(0) as usize) + 1;
                let row = (m.pos.y.max(0) as usize) + 1;
                return Some(InputEvent::MouseClick { col, row });
            }
            continue;
        }
        if rec.event_type != KEY_EVENT {
            continue;
        }
        let k = unsafe { rec.event.key };
        if k.key_down == 0 {
            continue;
        }
        let mods = k.control_key_state;
        let shift = (mods & SHIFT_PRESSED) != 0;
        let ctrl = (mods & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED)) != 0;
        let alt = (mods & (LEFT_ALT_PRESSED | RIGHT_ALT_PRESSED)) != 0;
        // AltGr auf deutschen Windows-Tastaturen setzt RIGHT_ALT + LEFT_CTRL
        let is_altgr = (mods & RIGHT_ALT_PRESSED) != 0 && (mods & LEFT_CTRL_PRESSED) != 0;

        match k.vk_code {
            0x26 /* VK_UP */ => {
                return Some(if alt {
                    InputEvent::AltUp
                } else if shift {
                    InputEvent::ShiftUp
                } else {
                    InputEvent::Up
                });
            }
            0x28 /* VK_DOWN */ => {
                return Some(if alt {
                    InputEvent::AltDown
                } else if shift {
                    InputEvent::ShiftDown
                } else {
                    InputEvent::Down
                });
            }
            0x25 /* VK_LEFT */ => {
                return Some(if shift { InputEvent::ShiftLeft } else { InputEvent::Left });
            }
            0x27 /* VK_RIGHT */ => {
                return Some(if shift { InputEvent::ShiftRight } else { InputEvent::Right });
            }
            0x21 /* VK_PRIOR */ => return Some(InputEvent::PageUp),
            0x22 /* VK_NEXT */ => return Some(InputEvent::PageDown),
            0x24 /* VK_HOME */ => {
                return Some(if shift { InputEvent::ShiftHome } else { InputEvent::Home });
            }
            0x23 /* VK_END */ => {
                return Some(if shift { InputEvent::ShiftEnd } else { InputEvent::End });
            }
            0x0D /* VK_RETURN */ => return Some(InputEvent::Enter),
            0x09 /* VK_TAB */ => return Some(InputEvent::TabKey),
            0x08 /* VK_BACK */ => return Some(InputEvent::Backspace),
            0x2E /* VK_DELETE */ => return Some(InputEvent::Delete),
            0x1B /* VK_ESCAPE */ => return Some(InputEvent::Esc),
            0x70 /* VK_F1 */ => return Some(InputEvent::F1),
            0x71 /* VK_F2 */ => return Some(InputEvent::F2),
            0x72 /* VK_F3 */ => return Some(InputEvent::F3),
            0x73 /* VK_F4 */ => {
                return Some(if shift { InputEvent::ShiftF4 } else { InputEvent::F4 });
            }
            0x74 /* VK_F5 */ => return Some(InputEvent::F5),
            0x75 /* VK_F6 */ => {
                return Some(if shift { InputEvent::ShiftF6 } else { InputEvent::F6 });
            }
            0x76 /* VK_F7 */ => return Some(InputEvent::F7),
            0x77 /* VK_F8 */ => {
                return Some(if shift { InputEvent::ShiftF8 } else { InputEvent::F8 });
            }
            0x78 /* VK_F9 */ => return Some(InputEvent::F9),
            0x79 /* VK_F10 */ => return Some(InputEvent::F10),
            _ => {}
        }

        if ctrl && !is_altgr {
            match k.vk_code {
                0x41 => return Some(InputEvent::CtrlA),
                0x43 => return Some(InputEvent::CtrlC),
                0x46 => return Some(InputEvent::CtrlF),
                0x4F => return Some(InputEvent::CtrlO),
                0x51 => return Some(InputEvent::CtrlQ),
                0x52 => return Some(InputEvent::CtrlR),
                0x53 => return Some(InputEvent::CtrlS),
                0x56 => return Some(InputEvent::CtrlV),
                0x58 => return Some(InputEvent::CtrlX),
                0x59 => return Some(InputEvent::CtrlY),
                0x5A => return Some(InputEvent::CtrlZ),
                0xDC | 0xE2 => return Some(InputEvent::CtrlBackslash),
                _ => {}
            }
            if k.u_char == 28 {
                return Some(InputEvent::CtrlBackslash);
            }
        }

        if k.u_char >= 0x20 {
            if let Some(ch) = char::from_u32(k.u_char as u32) {
                return Some(InputEvent::Char(ch));
            }
        }
    }
}

#[cfg_attr(windows, allow(dead_code))]
fn parse_sgr_mouse(body: &[u8]) -> Option<InputEvent> {
    // Format: `<btn;col;rowM` (Press) oder `<btn;col;rowm` (Release)
    let s = std::str::from_utf8(body).ok()?;
    let is_press = s.ends_with('M');
    if !is_press {
        return None; // Release ignorieren
    }
    let inner = s.strip_prefix('<')?.strip_suffix('M')?;
    let mut parts = inner.split(';');
    let btn: u32 = parts.next()?.parse().ok()?;
    let col: usize = parts.next()?.parse().ok()?;
    let row: usize = parts.next()?.parse().ok()?;
    match btn {
        64 => Some(InputEvent::MouseWheelUp),
        65 => Some(InputEvent::MouseWheelDown),
        0 => Some(InputEvent::MouseClick { col, row }),
        _ => None,
    }
}

/// `N;M~` (F5–F10) bzw. `1;MP..S` (F1–F4) mit beliebigem Modifier `M` → Funktionstaste.
/// Shift-Varianten mit eigener Bedeutung (Shift+F4/F6/F8) werden vorher exakt gematcht.
#[cfg_attr(windows, allow(dead_code))]
fn function_key_with_modifier(body: &[u8]) -> Option<InputEvent> {
    let s = std::str::from_utf8(body).ok()?;
    if let Some(rest) = s.strip_suffix('~') {
        let (num, modifier) = rest.split_once(';')?;
        modifier.parse::<u8>().ok()?;
        return match num {
            "11" => Some(InputEvent::F1),
            "12" => Some(InputEvent::F2),
            "13" => Some(InputEvent::F3),
            "14" => Some(InputEvent::F4),
            "15" => Some(InputEvent::F5),
            "17" => Some(InputEvent::F6),
            "18" => Some(InputEvent::F7),
            "19" => Some(InputEvent::F8),
            "20" => Some(InputEvent::F9),
            "21" => Some(InputEvent::F10),
            _ => None,
        };
    }
    let rest = s.strip_prefix("1;")?;
    let (modifier, key) = rest.split_at(rest.len().checked_sub(1)?);
    modifier.parse::<u8>().ok()?;
    match key {
        "P" => Some(InputEvent::F1),
        "Q" => Some(InputEvent::F2),
        "R" => Some(InputEvent::F3),
        "S" => Some(InputEvent::F4),
        _ => None,
    }
}

#[cfg_attr(windows, allow(dead_code))]
fn parse_escape_seq(seq: &[u8]) -> Option<InputEvent> {
    if seq.is_empty() {
        return Some(InputEvent::Esc);
    }
    match seq[0] {
        b'[' => {
            if seq.len() >= 2 && seq[1] == b'<' {
                return parse_sgr_mouse(&seq[1..]);
            }
            match &seq[1..] {
                b"A" => Some(InputEvent::Up),
                b"B" => Some(InputEvent::Down),
                b"C" => Some(InputEvent::Right),
                b"D" => Some(InputEvent::Left),
                b"1;2A" => Some(InputEvent::ShiftUp),
                b"1;2B" => Some(InputEvent::ShiftDown),
                b"1;2C" => Some(InputEvent::ShiftRight),
                b"1;2D" => Some(InputEvent::ShiftLeft),
                b"1;2H" => Some(InputEvent::ShiftHome),
                b"1;2F" => Some(InputEvent::ShiftEnd),
                b"1;3A" | b"1;4A" => Some(InputEvent::AltUp),
                b"1;3B" | b"1;4B" => Some(InputEvent::AltDown),
                b"H" | b"1~" | b"7~" => Some(InputEvent::Home),
                b"F" | b"4~" | b"8~" => Some(InputEvent::End),
                b"3~" => Some(InputEvent::Delete),
                b"5~" => Some(InputEvent::PageUp),
                b"6~" => Some(InputEvent::PageDown),
                b"11~" => Some(InputEvent::F1),
                b"12~" => Some(InputEvent::F2),
                b"13~" => Some(InputEvent::F3),
                b"14~" => Some(InputEvent::F4),
                b"1;2S" | b"14;2~" => Some(InputEvent::ShiftF4),
                b"15~" => Some(InputEvent::F5),
                b"17~" => Some(InputEvent::F6),
                b"17;2~" => Some(InputEvent::ShiftF6),
                b"18~" => Some(InputEvent::F7),
                b"19~" => Some(InputEvent::F8),
                b"19;2~" => Some(InputEvent::ShiftF8),
                b"20~" => Some(InputEvent::F9),
                b"21~" => Some(InputEvent::F10),
                // F-Tasten mit (nicht belegten) Modifiern, z. B. `ESC[15;3~` (Alt+F5) oder
                // `ESC[1;5P` (Strg+F1): wie die unmodifizierte Taste behandeln, statt sie zu
                // verschlucken – manche Terminals/Remote-Desktops melden „hängende“ Modifier.
                other if function_key_with_modifier(other).is_some() => {
                    function_key_with_modifier(other)
                }
                other if other.ends_with(b"A") => Some(InputEvent::Up),
                other if other.ends_with(b"B") => Some(InputEvent::Down),
                other if other.ends_with(b"C") => Some(InputEvent::Right),
                other if other.ends_with(b"D") => Some(InputEvent::Left),
                _ => None,
            }
        }
        b'O' => match &seq[1..] {
            b"A" => Some(InputEvent::Up),
            b"B" => Some(InputEvent::Down),
            b"C" => Some(InputEvent::Right),
            b"D" => Some(InputEvent::Left),
            b"H" => Some(InputEvent::Home),
            b"F" => Some(InputEvent::End),
            b"P" => Some(InputEvent::F1),
            b"Q" => Some(InputEvent::F2),
            b"R" => Some(InputEvent::F3),
            b"S" => Some(InputEvent::F4),
            // Legacy-Form mit Modifier, z. B. `ESC O 3 P` (Alt+F1 in Konsole)
            [d, k] if d.is_ascii_digit() => match k {
                b'P' => Some(InputEvent::F1),
                b'Q' => Some(InputEvent::F2),
                b'R' => Some(InputEvent::F3),
                b'S' => Some(InputEvent::F4),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

#[cfg(unix)]
pub(super) fn read_event() -> Option<InputEvent> {
    // Unknown keys and mouse releases are ignored. Only a closed or failed
    // input stream ends the event loop.
    while let Some(b) = read_raw_byte() {
        if let Some(event) = decode_input(b) {
            return Some(event);
        }
    }
    None
}

#[cfg(unix)]
fn decode_input(b: u8) -> Option<InputEvent> {
    match b {
        1 => Some(InputEvent::CtrlA),
        3 => Some(InputEvent::CtrlC),
        6 => Some(InputEvent::CtrlF),
        8 | 127 => Some(InputEvent::Backspace),
        15 => Some(InputEvent::CtrlO),
        17 => Some(InputEvent::CtrlQ),
        18 => Some(InputEvent::CtrlR),
        19 => Some(InputEvent::CtrlS),
        22 => Some(InputEvent::CtrlV),
        24 => Some(InputEvent::CtrlX),
        25 => Some(InputEvent::CtrlY),
        26 => Some(InputEvent::CtrlZ),
        28 => Some(InputEvent::CtrlBackslash),
        b'\r' | b'\n' => Some(InputEvent::Enter),
        b'\t' => Some(InputEvent::TabKey),
        0x1b => {
            if !poll_stdin(30) {
                return Some(InputEvent::Esc);
            }
            let mut seq = [0u8; 32];
            let mut len = 0usize;
            while len < seq.len() {
                if len > 0 && !poll_stdin(15) {
                    break;
                }
                let ch = read_raw_byte()?;
                seq[len] = ch;
                len += 1;
                if len == 2 && seq[0] == b'O' {
                    break;
                }
                if len >= 2 && seq[0] == b'[' && (0x40..=0x7E).contains(&ch) {
                    break;
                }
                if len == 1 && seq[0] != b'[' && seq[0] != b'O' {
                    break;
                }
            }
            if &seq[..len] == b"[200~" {
                return read_bracketed_paste().map(InputEvent::Paste);
            }
            parse_escape_seq(&seq[..len])
        }
        c if (0x20..=0x7E).contains(&c) => Some(InputEvent::Char(c as char)),
        // Mehrbyte-UTF-8 (Umlaute äöüÄÖÜß, €, …) sauber decodieren
        c if c >= 0xC0 => {
            let needed = if c & 0xE0 == 0xC0 {
                2
            } else if c & 0xF0 == 0xE0 {
                3
            } else if c & 0xF8 == 0xF0 {
                4
            } else {
                return None;
            };
            let mut utf = [0u8; 4];
            utf[0] = c;
            for slot in utf.iter_mut().take(needed).skip(1) {
                *slot = read_raw_byte()?;
            }
            std::str::from_utf8(&utf[..needed])
                .ok()
                .and_then(|s| s.chars().next())
                .map(InputEvent::Char)
        }
        _ => None,
    }
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

/// Kopiert Text in den internen Puffer + via OSC 52 direkt ins Desktop-Clipboard (+ wl-copy/xclip falls installiert).
pub(super) fn clipboard_copy(text: &str, internal: &mut String) {
    *internal = text.to_string();
    // 1. OSC 52 (funktioniert in modernen Linux-Terminals & über SSH ohne externe Tools!)
    let b64 = base64_encode(text.as_bytes());
    let mut out = io::stdout().lock();
    let _ = write!(out, "\x1b]52;c;{b64}\x07");
    let _ = out.flush();
    drop(out);

    // 2. Falls `wl-copy` / `xclip` / `xsel` vorhanden ist, zusätzlich setzen
    for (prog, args) in [
        ("wl-copy", &[][..]),
        ("xclip", &["-selection", "clipboard"][..]),
        ("xsel", &["--clipboard", "--input"][..]),
    ] {
        if let Ok(mut child) = ProcessCommand::new(prog)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            let _ = child.wait();
            break;
        }
    }
}

/// Liest Text aus System-Clipboard (falls Tool vorhanden), sonst aus internem Editor-Clipboard.
pub(super) fn clipboard_paste(internal: &str) -> String {
    for (prog, args) in [
        ("wl-paste", &["-n"][..]),
        ("xclip", &["-o", "-selection", "clipboard"][..]),
        ("xsel", &["--clipboard", "--output"][..]),
    ] {
        if let Ok(out) = ProcessCommand::new(prog)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
        {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).into_owned();
                if !s.is_empty() {
                    return s;
                }
            }
        }
    }
    internal.to_string()
}

// Die `return`s in den cfg-Blöcken sind nötig, sobald mehrere Plattform-Zweige kompiliert werden.
#[allow(clippy::needless_return)]
pub(super) fn open_external_detached(path: &std::path::Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    {
        return ProcessCommand::new("open")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("open fehlgeschlagen: {e}"));
    }
    #[cfg(target_os = "windows")]
    {
        // Bewusst nicht `cmd /C start`: cmd.exe würde `&`, `|`, `^`, `%` im Dateinamen
        // als Befehlstrenner interpretieren (Command-Injection über präparierte Namen).
        return ProcessCommand::new("explorer")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Windows-Start fehlgeschlagen: {e}"));
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        ProcessCommand::new("xdg-open")
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("xdg-open fehlgeschlagen: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_keys_and_sgr_mouse() {
        assert_eq!(parse_escape_seq(b"[A"), Some(InputEvent::Up));
        assert_eq!(parse_escape_seq(b"[B"), Some(InputEvent::Down));
        assert_eq!(parse_escape_seq(b"OB"), Some(InputEvent::Down));
        assert_eq!(parse_escape_seq(b"OC"), Some(InputEvent::Right));
        assert_eq!(parse_escape_seq(b"[1;2A"), Some(InputEvent::ShiftUp));
        assert_eq!(parse_escape_seq(b"[1;3B"), Some(InputEvent::AltDown));
        assert_eq!(parse_escape_seq(b"[1;4A"), Some(InputEvent::AltUp));
        assert_eq!(parse_escape_seq(b"OP"), Some(InputEvent::F1));
        // Modifier-Varianten (z. B. Konsole mit Alt) werden als normale F-Taste erkannt
        assert_eq!(parse_escape_seq(b"[15;3~"), Some(InputEvent::F5));
        assert_eq!(parse_escape_seq(b"[20;5~"), Some(InputEvent::F9));
        assert_eq!(parse_escape_seq(b"O3P"), Some(InputEvent::F1));
        assert_eq!(parse_escape_seq(b"[1;5Q"), Some(InputEvent::F2));
        // Shift+F6 behält seine eigene Bedeutung
        assert_eq!(parse_escape_seq(b"[17;2~"), Some(InputEvent::ShiftF6));
        assert_eq!(parse_escape_seq(b"OQ"), Some(InputEvent::F2));
        assert_eq!(parse_escape_seq(b"OR"), Some(InputEvent::F3));
        assert_eq!(parse_escape_seq(b"OS"), Some(InputEvent::F4));
        assert_eq!(parse_escape_seq(b"[15~"), Some(InputEvent::F5));
        assert_eq!(parse_escape_seq(b"[17~"), Some(InputEvent::F6));
        assert_eq!(parse_escape_seq(b"[18~"), Some(InputEvent::F7));
        assert_eq!(parse_escape_seq(b"[19~"), Some(InputEvent::F8));
        assert_eq!(parse_escape_seq(b"[19;2~"), Some(InputEvent::ShiftF8));
        assert_eq!(parse_escape_seq(b"[20~"), Some(InputEvent::F9));
        assert_eq!(parse_escape_seq(b"[21~"), Some(InputEvent::F10));
        assert_eq!(
            parse_escape_seq(b"[<0;12;5M"),
            Some(InputEvent::MouseClick { col: 12, row: 5 })
        );
        assert_eq!(
            parse_escape_seq(b"[<64;10;5M"),
            Some(InputEvent::MouseWheelUp)
        );
        assert_eq!(
            parse_escape_seq(b"[<65;10;5M"),
            Some(InputEvent::MouseWheelDown)
        );
        assert_eq!(parse_escape_seq(b"[<0;12;5m"), None);
    }
}
