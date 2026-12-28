//! The windows of the uninstaller and of the WebView2 notice. Velopack's `Update.exe` can show only its own
//! progress window, so the approved pages (list 4) are small Win32 windows that the uninstall hook of `pulse-app` opens
//! ( the hook may show a window, and Update.exe waits up to 60 s for it). Raw calls from `windows-sys`, as the rest
//! of this crate; no library. The way between the pages is `pulse_update::flow` (a macOS test machine tests it); this file only draws.
//!
//! One function, `show`, draws a page: a heading text, radio buttons or tick boxes with a small text under each, notes, and
//! buttons. A page that is closed, or that is still open when the time is up, answers `None`.

use pulse_texts::{Language, get_in};
use pulse_update::flow::{ASK_SECONDS, First, Pages, PinStep};
use pulse_update::uninstall::Pick;
use std::cell::RefCell;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{COLOR_BTNFACE, DEFAULT_GUI_FONT, DT_CALCRECT, DT_LEFT, DT_WORDBREAK, DrawTextW, GetDC, GetStockObject, ReleaseDC, SelectObject};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Shell::ShellExecuteW;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_AUTORADIOBUTTON, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW,
    DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW, GetSystemMetrics, IDC_ARROW, IsDialogMessageW, KillTimer, LoadCursorW, MSG, PostQuitMessage, RegisterClassExW,
    SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, SendMessageW, SetForegroundWindow, SetTimer, ShowWindow, TranslateMessage, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_NEXTDLGCTL, WM_SETFONT,
    WM_TIMER, WNDCLASSEXW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_EX_TOPMOST, WS_GROUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, ES_AUTOHSCROLL, ES_PASSWORD, GetWindowTextW,
};

const CLASS: &str = "PulseUninstallPage";
const WIDTH: i32 = 500;
const MARGIN: i32 = 16;
const ID_BUTTON: i32 = 100;
/// The id of the default button (Enter) and of the Escape key, as `IsDialogMessageW` sends them.
const ID_OK: i32 = 1;
const ID_CANCEL: i32 = 2;
const WEBVIEW2_PAGE: &str = "https://developer.microsoft.com/microsoft-edge/webview2/";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Radio,
    Check,
}

struct Item {
    kind: Kind,
    label: String,
    detail: Option<String>,
    on: bool,
}

struct Spec {
    title: String,
    body: Option<String>,
    items: Vec<Item>,
    notes: Vec<String>,
    buttons: Vec<String>,
    /// The button that Enter presses.
    default_button: usize,
    /// A box for a PIN (the letters show as dots), above the buttons.
    input: bool,
}

/// What the person did on a page: the button and the state of each item.
struct Answered {
    button: usize,
    on: Vec<bool>,
    /// The text of the PIN box; empty when the page has none.
    text: String,
}

struct State {
    items: Vec<HWND>,
    edit: Option<HWND>,
    n_buttons: usize,
    deadline: Instant,
    result: Option<Answered>,
}

thread_local! {
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

unsafe extern "system" fn proc_(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            let id = (wparam & 0xffff) as i32;
            let notify = ((wparam >> 16) & 0xffff) as u32;
            // BN_CLICKED is 0. An item click needs no work here (the auto buttons keep their own state).
            if notify == 0 {
                STATE.with(|s| {
                    let mut s = s.borrow_mut();
                    let Some(st) = s.as_mut() else { return };
                    let button = if id == ID_OK { Some(usize::MAX) } else if id >= ID_BUTTON && ((id - ID_BUTTON) as usize) < st.n_buttons { Some((id - ID_BUTTON) as usize) } else { None };
                    if id == ID_CANCEL {
                        // SAFETY: the window is ours and on this thread.
                        unsafe { DestroyWindow(hwnd) };
                    } else if let Some(b) = button {
                        // SAFETY: the item windows were made by `show` and live until DestroyWindow.
                        let on = st.items.iter().map(|&h| unsafe { SendMessageW(h, BM_GETCHECK, 0, 0) } == 1).collect();
                        let text = st
                            .edit
                            .map(|h| {
                                let mut buf = [0u16; 64];
                                // SAFETY: the box was made by `show`; the buffer has room for its length.
                                let n = unsafe { GetWindowTextW(h, buf.as_mut_ptr(), buf.len() as i32) };
                                String::from_utf16_lossy(&buf[..n.max(0) as usize])
                            })
                            .unwrap_or_default();
                        st.result = Some(Answered { button: b, on, text });
                        unsafe { DestroyWindow(hwnd) };
                    }
                });
            }
            0
        }
        WM_TIMER => {
            let late = STATE.with(|s| s.borrow().as_ref().is_some_and(|st| Instant::now() >= st.deadline));
            if late {
                // SAFETY: our window.
                unsafe { DestroyWindow(hwnd) };
            }
            0
        }
        WM_CLOSE => {
            // SAFETY: our window.
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_DESTROY => {
            // SAFETY: ends the loop of `show`.
            unsafe {
                KillTimer(hwnd, 1);
                PostQuitMessage(0)
            };
            0
        }
        // SAFETY: the default handler for every other message.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn register() -> bool {
    // SAFETY: a plain window class; the name and the module live for the whole process.
    unsafe {
        let class = wide(CLASS);
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(proc_),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: GetModuleHandleW(null()),
            hIcon: null_mut(),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_BTNFACE as usize + 1) as *mut _,
            lpszMenuName: null(),
            lpszClassName: class.as_ptr(),
            hIconSm: null_mut(),
        };
        // 0 when the class exists already (a second page): that is fine.
        RegisterClassExW(&wc);
    }
    true
}

/// The height of `text` in `width` pixels with the dialog font.
fn text_height(text: &str, width: i32) -> i32 {
    // SAFETY: the screen DC and the stock font; both are released/not owned.
    unsafe {
        let dc = GetDC(null_mut());
        let old = SelectObject(dc, GetStockObject(DEFAULT_GUI_FONT));
        let mut rc = RECT { left: 0, top: 0, right: width, bottom: 0 };
        let w = wide(text);
        DrawTextW(dc, w.as_ptr(), -1, &mut rc, DT_CALCRECT | DT_WORDBREAK | DT_LEFT);
        SelectObject(dc, old);
        ReleaseDC(null_mut(), dc);
        rc.bottom + 2
    }
}

/// Draw one page and wait. `None`: closed, Escape, or the time is up.
fn show(spec: &Spec, deadline: Instant) -> Option<Answered> {
    if Instant::now() >= deadline {
        return None;
    }
    register();
    let inner = WIDTH - 2 * MARGIN;
    // SAFETY: Win32 calls on this thread; every handle comes from the call before it and ends with the window.
    unsafe {
        let font = GetStockObject(DEFAULT_GUI_FONT);
        let hinst = GetModuleHandleW(null());
        let class = wide(CLASS);
        let title = wide(&spec.title);
        let style = WS_CAPTION | WS_SYSMENU;
        // Measure, then size the window to the client area that we need.
        let mut y = MARGIN;
        let mut plan: Vec<(String, i32, i32, i32, i32, u32, Option<usize>)> = Vec::new();
        // (text, x, y, w, h, style, item index) for statics: style 0 = static. Items and buttons are made below.
        let mut statics: Vec<(String, i32, i32, i32, i32)> = Vec::new();
        let mut item_pos: Vec<(i32, i32)> = Vec::new();
        if let Some(b) = &spec.body {
            let h = text_height(b, inner);
            statics.push((b.clone(), MARGIN, y, inner, h));
            y += h + 12;
        }
        for it in &spec.items {
            item_pos.push((y, 20));
            y += 22;
            if let Some(d) = &it.detail {
                let h = text_height(d, inner - 22);
                statics.push((d.clone(), MARGIN + 22, y, inner - 22, h));
                y += h + 10;
            }
        }
        if !spec.items.is_empty() {
            y += 4;
        }
        for n in &spec.notes {
            let h = text_height(n, inner);
            statics.push((n.clone(), MARGIN, y, inner, h));
            y += h + 8;
        }
        let input_y = y;
        if spec.input {
            y += 30;
        }
        y += 8;
        let button_y = y;
        y += 28 + MARGIN;
        let _ = &mut plan;
        let mut frame = RECT { left: 0, top: 0, right: WIDTH, bottom: y };
        AdjustWindowRectEx(&mut frame, style, 0, WS_EX_TOPMOST);
        let (fw, fh) = (frame.right - frame.left, frame.bottom - frame.top);
        let (sx, sy) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let (px, py) = (((sx - fw) / 2).max(0), ((sy - fh) / 3).max(0));
        let _ = CW_USEDEFAULT;
        let hwnd = CreateWindowExW(WS_EX_TOPMOST, class.as_ptr(), title.as_ptr(), style, px, py, fw, fh, null_mut(), null_mut(), hinst, null());
        if hwnd.is_null() {
            return None;
        }
        let child = |class: &str, text: &str, style: u32, x: i32, y: i32, w: i32, h: i32, id: i32| -> HWND {
            let c = wide(class);
            let t = wide(text);
            let hw = CreateWindowExW(0, c.as_ptr(), t.as_ptr(), WS_CHILD | WS_VISIBLE | style, x, y, w, h, hwnd, id as isize as *mut _, hinst, null());
            SendMessageW(hw, WM_SETFONT, font as usize, 1);
            hw
        };
        for (text, x, ty, w, h) in &statics {
            child("STATIC", text, 0, *x, *ty, *w, *h, -1);
        }
        let mut items = Vec::new();
        for (i, it) in spec.items.iter().enumerate() {
            let (iy, ih) = item_pos[i];
            let st = match it.kind {
                Kind::Radio => BS_AUTORADIOBUTTON as u32 | WS_TABSTOP | if i == 0 { WS_GROUP } else { 0 },
                Kind::Check => BS_AUTOCHECKBOX as u32 | WS_TABSTOP,
            };
            let h = child("BUTTON", &it.label, st, MARGIN, iy, inner, ih, 200 + i as i32);
            if it.on {
                SendMessageW(h, BM_SETCHECK, 1, 0);
            }
            items.push(h);
        }
        let edit = spec.input.then(|| child("EDIT", "", WS_BORDER | ES_PASSWORD as u32 | ES_AUTOHSCROLL as u32 | WS_TABSTOP, MARGIN, input_y, inner, 22, 300));
        let nb = spec.buttons.len() as i32;
        let bw = ((inner - (nb - 1) * 8) / nb.max(1)).clamp(90, 230);
        let mut x = MARGIN + inner - (bw * nb + 8 * (nb - 1));
        for (i, b) in spec.buttons.iter().enumerate() {
            let is_def = i == spec.default_button;
            let st = if is_def { BS_DEFPUSHBUTTON as u32 } else { BS_PUSHBUTTON as u32 } | WS_TABSTOP;
            child("BUTTON", b, st, x, button_y, bw, 28, if is_def { ID_OK } else { ID_BUTTON + i as i32 });
            x += bw + 8;
        }
        let _ = GetClientRect;
        STATE.with(|s| *s.borrow_mut() = Some(State { items, edit, n_buttons: spec.buttons.len(), deadline, result: None }));
        SetTimer(hwnd, 1, 250, None);
        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
        if let Some(e) = edit {
            // The cursor starts in the PIN box.
            SendMessageW(hwnd, WM_NEXTDLGCTL, e as usize, 1);
        }
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(hwnd, &msg) == 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
    let done = STATE.with(|s| s.borrow_mut().take()).and_then(|s| s.result);
    // The default button has the id of OK: it answers `usize::MAX`; the caller wants its index.
    done.map(|a| if a.button == usize::MAX { Answered { button: spec.default_button, on: a.on, text: a.text } } else { a })
}

/// A tick box with its small text.
fn pick_item(title: String, detail: String) -> Item {
    Item { kind: Kind::Check, label: title, detail: Some(detail), on: false }
}

/// The pages of the uninstaller, in the language of the PC.
pub struct UninstallPages {
    lang: &'static Language,
    deadline: Instant,
}

impl UninstallPages {
    pub fn new(seconds: u64) -> Self {
        let lang = pulse_texts::resolve(&pulse_texts::system_language());
        UninstallPages { lang, deadline: Instant::now() + Duration::from_secs(seconds) }
    }

    /// The pages with the time of `flow::ASK_SECONDS`.
    pub fn standard() -> Self {
        Self::new(ASK_SECONDS)
    }

    /// A text of the language of the PC. (The name holds `text_for`: the test of the text files looks for keys on such lines.)
    fn text_for(&self, key: &str) -> String {
        get_in(self.lang, key)
    }
}

/// A conversation with the running service of the user, for the PIN step only: `status.get` and `pin.open`.
struct ParentDoor {
    reader: pulse_door_client::PipeReader,
    writer: pulse_door_client::PipeWriter,
    next: u64,
}

enum PinTry {
    Right,
    Wrong,
    /// A wait after many wrong PINs: no more tries now.
    Busy,
}

impl ParentDoor {
    /// The door of the service of this person. `None` when no service answers (nothing can be checked then).
    fn open() -> Option<ParentDoor> {
        let data = crate::config::data_dir_for_user(&|k| std::env::var(k).ok()).ok()?;
        let own = crate::os::own_identity().ok()?;
        let address = crate::config::door_address_for_user(&data, &own);
        let pipe = pulse_door_client::connect_any(&address, Duration::ZERO).ok()?;
        let (mut reader, writer) = (pipe.reader().ok()?, pipe.writer().ok()?);
        reader.set_read_timeout(Some(Duration::from_secs(5))).ok()?;
        let mut door = ParentDoor { reader, writer, next: 1 };
        let hello = serde_json::json!({ "door_version": 1, "client": "cli", "client_version": pulse_update::version::app_version() });
        door.call("hello", hello).ok()?;
        Some(door)
    }

    /// One call. `Err` holds the `error` object of the answer, or `null` when the door did not answer.
    fn call(&mut self, method: &str, params: serde_json::Value) -> Result<serde_json::Value, serde_json::Value> {
        let id = self.next;
        self.next += 1;
        let request = serde_json::json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.writer.send(&format!("{request}\n")).map_err(|_| serde_json::Value::Null)?;
        loop {
            let line = self.reader.read_line().map_err(|_| serde_json::Value::Null)?.ok_or(serde_json::Value::Null)?;
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
            if v["id"].as_u64() != Some(id) {
                continue;
            }
            return match v.get("error") {
                Some(e) => Err(e.clone()),
                None => Ok(v["result"].clone()),
            };
        }
    }

    /// Family mode is on and this is the light version (the service runs as the child, who can remove it).
    fn family_on_light(&mut self) -> bool {
        self.call("status.get", serde_json::json!({})).is_ok_and(|r| r["family"]["on"] == true && r["family"]["light"] == true)
    }

    fn pin_open(&mut self, pin: &str) -> PinTry {
        match self.call("pin.open", serde_json::json!({ "pin": pin })) {
            Ok(_) => PinTry::Right,
            // `busy` (-32005): a wait after wrong tries.
            Err(e) if e["code"] == -32005 => PinTry::Busy,
            Err(_) => PinTry::Wrong,
        }
    }
}

impl Pages for UninstallPages {
    /// The parent's PIN first, on the light version with family mode on. It is a speed bump: the program is removed anyway (a hook
    /// cannot stop it), but without the right PIN the data is kept. A service that does not answer cannot say, so nothing is asked.
    fn parent_pin(&mut self) -> PinStep {
        let Some(mut door) = ParentDoor::open() else { return PinStep::NotNeeded };
        if !door.family_on_light() {
            return PinStep::NotNeeded;
        }
        let mut wrong = false;
        for _ in 0..3 {
            let spec = Spec {
                title: self.text_for("Uni_Pin_Title"),
                body: Some(self.text_for("Uni_Pin_Body")),
                items: vec![],
                notes: if wrong { vec![self.text_for("Uni_Pin_Wrong")] } else { vec![] },
                buttons: vec![self.text_for("Uni_Next"), self.text_for("Uni_Keep_T")],
                default_button: 0,
                input: true,
            };
            let Some(a) = show(&spec, self.deadline) else { return PinStep::NotRight };
            if a.button != 0 {
                return PinStep::NotRight;
            }
            match door.pin_open(a.text.trim()) {
                PinTry::Right => return PinStep::Right,
                PinTry::Wrong => wrong = true,
                PinTry::Busy => return PinStep::NotRight,
            }
        }
        PinStep::NotRight
    }

    fn choose(&mut self) -> Option<First> {
        let radio = |title: String, detail: String, on: bool| Item { kind: Kind::Radio, label: title, detail: Some(detail), on };
        let spec = Spec {
            title: self.text_for("Uni_Title"),
            body: Some(self.text_for("Uni_Body")),
            items: vec![
                radio(self.text_for("Uni_All_T"), self.text_for("Uni_All_D"), false),
                radio(self.text_for("Uni_Keep_T"), self.text_for("Uni_Keep_D"), true),
                radio(self.text_for("Uni_Pick_T"), self.text_for("Uni_Pick_D"), false),
            ],
            notes: vec![self.text_for("Uni_Old"), self.text_for("Uni_Always")],
            buttons: vec![self.text_for("Uni_Next")],
            default_button: 0,
            input: false,
        };
        let a = show(&spec, self.deadline)?;
        match a.on.iter().position(|&o| o) {
            Some(0) => Some(First::All),
            Some(2) => Some(First::Pick),
            _ => Some(First::Keep),
        }
    }

    fn pick_list(&mut self) -> Option<Pick> {
        let spec = Spec {
            title: self.text_for("Uni_PickList_Title"),
            body: None,
            items: vec![
                pick_item(self.text_for("Uni_Pick_History_T"), self.text_for("Uni_Pick_History_D")),
                pick_item(self.text_for("Uni_Pick_Safety_T"), self.text_for("Uni_Pick_Safety_D")),
                pick_item(self.text_for("Uni_Pick_Logs_T"), self.text_for("Uni_Pick_Logs_D")),
            ],
            notes: vec![self.text_for("Uni_Pick_Note")],
            buttons: vec![self.text_for("Uni_Next")],
            default_button: 0,
            input: false,
        };
        let a = show(&spec, self.deadline)?;
        Some(Pick { history: a.on[0], safety: a.on[1], logs: a.on[2] })
    }

    fn confirm_all(&mut self) -> Option<bool> {
        let spec = Spec {
            title: self.text_for("Uni_Confirm_Title"),
            body: Some(self.text_for("Uni_Confirm_Body")),
            items: vec![],
            notes: vec![],
            buttons: vec![self.text_for("Uni_Confirm_Yes"), self.text_for("Uni_Back")],
            // Enter means "go back": the safe answer.
            default_button: 1,
            input: false,
        };
        show(&spec, self.deadline).map(|a| a.button == 0)
    }

    fn ask_pulse2(&mut self) -> Option<bool> {
        let spec = Spec {
            title: self.text_for("Uni_P2_Title"),
            body: Some(self.text_for("Uni_P2_Body")),
            items: vec![],
            notes: vec![],
            buttons: vec![self.text_for("Uni_P2_Yes"), self.text_for("Uni_P2_No")],
            default_button: 1,
            input: false,
        };
        show(&spec, self.deadline).map(|a| a.button == 0)
    }
}

/// The WebView2 notice (list 4): Pulse's window cannot open without the runtime of Microsoft. One button opens the page of
/// Microsoft in the browser (Pulse downloads nothing); the other one closes the notice. Waits for the person.
pub fn webview2_notice() {
    let l = pulse_texts::resolve(&pulse_texts::system_language());
    let spec = Spec {
        title: get_in(l, "Inst_Web_Title"),
        body: Some(get_in(l, "Inst_Web_Body")),
        items: vec![],
        notes: vec![],
        buttons: vec![get_in(l, "Inst_Web_Get"), get_in(l, "Inst_Close")],
        default_button: 0,
        input: false,
    };
    // A notice has no time limit: nobody waits for it.
    let far = Instant::now() + Duration::from_secs(3600);
    if show(&spec, far).is_some_and(|a| a.button == 0) {
        let verb = wide("open");
        let url = wide(WEBVIEW2_PAGE);
        // SAFETY: NUL-terminated strings; no window, no folder, no parameters.
        unsafe { ShellExecuteW(null_mut(), verb.as_ptr(), url.as_ptr(), null(), null(), SW_SHOW) };
    }
}

/// The notice "Pulse did not start" (a full disk, or any other reason of a failed start). One button closes it. The service
/// program has no console, so this is the only place the person is told. Waits for the person (a notice has no time limit).
pub fn start_failed_notice(title: &str, body: &str, close: &str) {
    let spec = Spec { title: title.to_string(), body: Some(body.to_string()), items: vec![], notes: vec![], buttons: vec![close.to_string()], default_button: 0, input: false };
    let far = Instant::now() + Duration::from_secs(3600);
    let _ = show(&spec, far);
}
