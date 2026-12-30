//! Control Center (port of ControlCenter.cs): connectivity, appearance, power mode, display, sound and now playing.

use std::sync::{Arc, Mutex};

use tiny_skia::Pixmap;
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as Manager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus as Playback,
};
use windows::Storage::Streams::DataReader;

use crate::fly_wifi::{self, spawn};
use crate::flyout::{ink, white, Cmd, Content, Ui, ACCENT4};
use crate::menubar::net;
use crate::sysctl;

const ID_WIFI_DOT: u32 = 1;
const ID_WIFI_TEXT: u32 = 2;
const ID_BT_DOT: u32 = 3;
const ID_BT_TEXT: u32 = 4;
const ID_DARK: u32 = 5;
const ID_POWER_DOT: u32 = 6;
const ID_POWER_TEXT: u32 = 7;
const ID_BRIGHT: u32 = 8;
const ID_VOL: u32 = 9;
const ID_PREV: u32 = 10;
const ID_PLAY: u32 = 11;
const ID_NEXT: u32 = 12;
const ID_DISPLAY_TEXT: u32 = 13;
const ID_SOUND_TEXT: u32 = 14;
const ID_SAVER_DOT: u32 = 15;
const ID_SAVER_TEXT: u32 = 16;
const ID_QUICK_CALC: u32 = 17;
const ID_QUICK_SHOT: u32 = 18;
const ID_QUICK_CLOCK: u32 = 19;
const ID_QUICK_WINSET: u32 = 23;
const ID_AIRDROP_TOGGLE: u32 = 24;
const ID_AIRDROP_COPY: u32 = 25;
const ID_AIRDROP_FOLDER: u32 = 26;
const ID_AIRDROP_NEARBY: u32 = 27;
const ID_AIRDROP_BT: u32 = 28;
const ID_AIRDROP_RENAME: u32 = 29;
const ID_AIRDROP_EXTRAS: u32 = 199;
const ID_AIRDROP_PEER: u32 = 200; // 200..216: auto-discovered LAN peers
const ID_BACK: u32 = 20;
const ID_FOOTER: u32 = 21;
const ID_EDIT_CONTROLS: u32 = 22;
/// detail pages: power modes, output devices, monitor sliders, paired Bluetooth devices
const ID_PM: u32 = 30;
const ID_OUT: u32 = 40;
const ID_MON: u32 = 60;
const ID_BT_DEV: u32 = 100;
const MAX_ROWS: usize = 16;

/// The panel shows one page at a time; a tile's text opens its page, the chevron comes back (macOS).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Main,
    Bluetooth,
    Power,
    Display,
    Sound,
    AirDrop,
}

static MANAGER: Mutex<Option<Manager>> = Mutex::new(None);
/// what the slow reads said last time (Energy Saver ~90 ms, the Wi-Fi name ~30 ms), shown while they run again
static LAST_SAVER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static LAST_WIFI: Mutex<String> = Mutex::new(String::new());

pub(crate) fn session() -> Option<Session> {
    let mut m = MANAGER.lock().unwrap();
    if m.is_none() {
        *m = Manager::RequestAsync().and_then(|o| o.get()).ok();
    }
    m.as_ref()?.GetCurrentSession().ok()
}

struct Media {
    title: String,
    artist: String,
    playing: bool,
    art: Option<Pixmap>,
}

#[derive(Default)]
struct State {
    wifi_on: Option<bool>,
    wifi_sub: String,
    bt: Option<bool>, // None = no radio
    bt_looked: bool,
    brightness: Option<f32>,
    volume: Option<f32>,
    media: Option<Media>,
    /// Energy Saver holding the power mode, once read on the worker
    saver: Option<bool>,
    /// Energy Saver's own on/off switch as Windows reports it; None on a machine without one (no tile)
    saver_tile: Option<bool>,
    /// external monitors with DDC/CI brightness (None: not read yet)
    monitors: Option<Vec<sysctl::Monitor>>,
    /// playback devices, read when the Sound page opens
    outputs: Option<Vec<sysctl::AudioOut>>,
    /// paired Bluetooth devices, read when the Bluetooth page opens
    bt_devs: Option<Vec<sysctl::BtDevice>>,
}

/// (pending value, worker running)
type Job<T> = Arc<Mutex<(Option<T>, bool)>>;

pub struct ControlCenter {
    hwnd: isize,
    st: Arc<Mutex<State>>,
    dark: bool,
    power: usize,
    /// Energy Saver holds the system at Efficiency over `power`
    saver: bool,
    /// slider values while dragging (the worker's reads must not fight the mouse)
    drag: Option<(u32, f32)>,
    bright_job: Job<u8>,
    vol_job: Job<f32>,
    mon_job: Job<(usize, u8)>,
    page: Page,
    airdrop_extras: bool,
}

fn wifi_sub(on: Option<bool>) -> String {
    if on.is_none() { return crate::i18n::t("Unavailable").into(); }
    if on == Some(false) {
        return crate::i18n::t("Off").into();
    }
    match net::current() {
        Some((ssid, _)) => ssid,
        None if net::wired() => crate::i18n::t("Not connected · Ethernet").into(),
        None => crate::i18n::t("Not connected").into(),
    }
}

fn read_media(st: &Mutex<State>) {
    let read = || -> Option<Media> {
        let s = session()?;
        let p = s.TryGetMediaPropertiesAsync().ok()?.get().ok()?;
        let title = p.Title().ok()?.to_string();
        if title.is_empty() {
            return None;
        }
        let mut artist = p.Artist().map(|a| a.to_string()).unwrap_or_default();
        if artist.is_empty() {
            let id = s.SourceAppUserModelId().map(|a| a.to_string()).unwrap_or_default();
            artist = crate::shell::friendly_name(None, Some(&id), &id);
        }
        let playing = s.GetPlaybackInfo().and_then(|i| i.PlaybackStatus()).is_ok_and(|x| x == Playback::Playing);
        // keep the old art while the song is the same
        let same = st.lock().unwrap().media.as_ref().is_some_and(|m| m.title == title);
        let art = if same {
            st.lock().unwrap().media.as_mut().and_then(|m| m.art.take())
        } else {
            (|| -> Option<Pixmap> {
                let stream = p.Thumbnail().ok()?.OpenReadAsync().ok()?.get().ok()?;
                let size = stream.Size().ok()? as u32;
                if size == 0 || size > 8 << 20 {
                    return None;
                }
                let r = DataReader::CreateDataReader(&stream).ok()?;
                r.LoadAsync(size).ok()?.get().ok()?;
                let mut buf = vec![0u8; size as usize];
                r.ReadBytes(&mut buf).ok()?;
                crate::gfx::image_bytes(&buf, 120)
            })()
        };
        Some(Media { title, artist, playing, art })
    };
    let m = read();
    st.lock().unwrap().media = m;
}

impl ControlCenter {
    pub fn new() -> ControlCenter {
        // only cheap reads here: the panel opens at once and the worker fills in the rest
        let st = State { wifi_on: None, wifi_sub: LAST_WIFI.lock().unwrap().clone(), bt: None, ..Default::default() };
        ControlCenter {
            hwnd: 0, st: Arc::new(Mutex::new(st)), dark: sysctl::dark(), power: sysctl::power_mode(),
            saver: LAST_SAVER.load(std::sync::atomic::Ordering::Relaxed), drag: None,
            bright_job: Arc::new(Mutex::new((None, false))), vol_job: Arc::new(Mutex::new((None, false))),
            mon_job: Arc::new(Mutex::new((None, false))), page: Page::Main, airdrop_extras: false,
        }
    }

    fn work(&self, f: impl FnOnce(&Mutex<State>) + Send + 'static) {
        let st = self.st.clone();
        spawn(self.hwnd, move || f(&st));
    }

    /// Latest-value-wins setter: one worker drains the slot so a fast drag never queues a backlog.
    fn push_job<T: Send + 'static + Copy>(&self, slot: &Job<T>, v: T, apply: fn(T)) {
        let start = {
            let mut s = slot.lock().unwrap();
            s.0 = Some(v);
            !std::mem::replace(&mut s.1, true)
        };
        if start {
            let slot = slot.clone();
            std::thread::spawn(move || {
                unsafe {
                    let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
                }
                loop {
                    let next = {
                        let mut s = slot.lock().unwrap();
                        let n = s.0.take();
                        if n.is_none() {
                            s.1 = false;
                        }
                        n
                    };
                    match next {
                        Some(v) => apply(v),
                        None => break,
                    }
                }
            });
        }
    }

    fn slider_value(&self, id: u32, fx: f32, _w: f32) -> f32 {
        if self.page == Page::Main && (id == ID_BRIGHT || id == ID_VOL) {
            fx.clamp(0.0, 1.0)
        } else {
            ((fx * SUB_SLIDER_W - 6.0) / (SUB_SLIDER_W - 12.0).max(1.0)).clamp(0.0, 1.0)
        }
    }

    fn set_slider(&mut self, id: u32, v: f32) {
        self.drag = Some((id, v));
        let pct = (v * 100.0).round() as u8;
        if id == ID_VOL {
            self.st.lock().unwrap().volume = Some(v);
            self.push_job(&self.vol_job.clone(), v, sysctl::set_volume);
        } else if id >= ID_MON && id < ID_MON + MAX_ROWS as u32 {
            let i = (id - ID_MON) as usize;
            if let Some(m) = self.st.lock().unwrap().monitors.as_mut().and_then(|m| m.get_mut(i)) {
                m.level = pct;
            }
            self.push_job(&self.mon_job.clone(), (i, pct), sysctl::set_monitor_brightness);
        } else {
            let mut st = self.st.lock().unwrap();
            if st.brightness.is_some() {
                st.brightness = Some(v);
                drop(st);
                self.push_job(&self.bright_job.clone(), pct, sysctl::set_brightness);
            } else {
                // a desktop: the Display tile drives every external monitor together
                for m in st.monitors.iter_mut().flatten() {
                    m.level = pct;
                }
                drop(st);
                self.push_job(&self.mon_job.clone(), (usize::MAX, pct), sysctl::set_monitor_brightness);
            }
        }
    }

    fn is_slider(id: u32) -> bool {
        id == ID_BRIGHT || id == ID_VOL || (ID_MON..ID_MON + MAX_ROWS as u32).contains(&id)
    }

    fn open_page(&mut self, p: Page) {
        self.page = p;
        match p {
            Page::Sound => self.work(|st| {
                let outs = sysctl::audio_outputs();
                let mut s = st.lock().unwrap();
                s.outputs = Some(outs);
            }),
            Page::Bluetooth => self.work(|st| {
                let devs = sysctl::bt_paired();
                st.lock().unwrap().bt_devs = Some(devs);
            }),
            Page::Display => self.work(|st| {
                let mons = sysctl::monitors();
                st.lock().unwrap().monitors = Some(mons);
            }),
            Page::Power | Page::Main | Page::AirDrop => {}
        }
    }

    fn media_cmd(&self, id: u32) {
        self.work(move |st| {
            if let Some(s) = session() {
                let _ = match id {
                    ID_PREV => s.TrySkipPreviousAsync(),
                    ID_NEXT => s.TrySkipNextAsync(),
                    _ => s.TryTogglePlayPauseAsync(),
                }
                .and_then(|o| o.get());
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
            read_media(st);
        });
    }
}

const PANEL_W: f32 = 358.0; // 2 * 13 margin + 2 * 10 padding + 312 content
const SUB_SLIDER_W: f32 = PANEL_W - 26.0 - 20.0 - 20.0;

impl Content for ControlCenter {
    fn width(&self) -> f32 {
        PANEL_W
    }
    fn padding(&self) -> (f32, f32) {
        (10.0, 10.0)
    }
    fn bare_glass(&self) -> bool {
        self.page == Page::Main
    }
    fn panel_scale(&self) -> f32 {
        crate::config::Config::load().cc_scale.clamp(0.85, 1.25) as f32
    }
    fn period_ms(&self) -> u32 {
        2000
    }
    fn opened(&mut self, hwnd: isize) {
        self.hwnd = hwnd;
        self.work(|st| {
            let on = fly_wifi::is_on();
            let sub = wifi_sub(on);
            *LAST_WIFI.lock().unwrap() = sub.clone();
            {
                let mut s = st.lock().unwrap();
                s.wifi_on = on;
                s.wifi_sub = sub;
                s.volume = sysctl::volume();
            }
            let saver = sysctl::power_saver();
            LAST_SAVER.store(saver, std::sync::atomic::Ordering::Relaxed);
            let tile = sysctl::energy_saver_on();
            {
                let mut s = st.lock().unwrap();
                s.saver = Some(saver);
                s.saver_tile = tile;
            }
            read_media(st);
            let bt = sysctl::bluetooth().map(|r| r.State().is_ok_and(|x| x == windows::Devices::Radios::RadioState::On));
            {
                let mut s = st.lock().unwrap();
                s.bt = bt;
                s.bt_looked = true;
            }
            let b = sysctl::brightness();
            st.lock().unwrap().brightness = b.map(|b| b as f32 / 100.0);
            let mons = sysctl::monitors();
            st.lock().unwrap().monitors = Some(mons);
        });
    }
    fn tick(&mut self) {
        match self.page {
            // a device connecting or dropping shows within a couple of seconds
            Page::Bluetooth => self.work(|st| {
                let devs = sysctl::bt_paired();
                st.lock().unwrap().bt_devs = Some(devs);
            }),
            _ => self.work(read_media),
        }
    }
    fn key(&mut self, vk: u32) -> Cmd {
        if vk == 0x1B && self.page != Page::Main {
            self.page = Page::Main;
        }
        Cmd::None
    }

    fn press(&mut self, id: u32, fx: f32) {
        if Self::is_slider(id) {
            let v = self.slider_value(id, fx, SUB_SLIDER_W);
            self.set_slider(id, v);
        }
    }
    fn drag(&mut self, id: u32, fx: f32) {
        if Self::is_slider(id) {
            let v = self.slider_value(id, fx, SUB_SLIDER_W);
            self.set_slider(id, v);
        }
    }
    fn release(&mut self, _id: u32, _fx: f32) {
        self.drag = None;
    }

    fn click(&mut self, id: u32, _fx: f32) -> Cmd {
        match id {
            ID_WIFI_DOT => {
                let on = {
                    let mut s = self.st.lock().unwrap();
                    let Some(current) = s.wifi_on.take() else { return Cmd::None };
                    s.wifi_sub = crate::i18n::t("Checking Wi-Fi…").into();
                    !current
                };
                self.work(move |st| {
                    if fly_wifi::set_on(on) {
                        std::thread::sleep(std::time::Duration::from_millis(if on { 1500 } else { 200 }));
                    }
                    let actual = fly_wifi::is_on();
                    let sub = if actual.is_some() && actual != Some(on) {
                        crate::i18n::t("Windows could not change Wi-Fi state").into()
                    } else { wifi_sub(actual) };
                    let mut s = st.lock().unwrap();
                    s.wifi_on = actual;
                    s.wifi_sub = sub;
                });
            }
            ID_WIFI_TEXT => return Cmd::OpenWifi,
            ID_BT_DOT => {
                let on = {
                    let mut s = self.st.lock().unwrap();
                    let Some(b) = s.bt else { return Cmd::None };
                    s.bt = Some(!b);
                    !b
                };
                let page = self.page == Page::Bluetooth;
                self.work(move |st| {
                    if let Some(r) = sysctl::bluetooth() {
                        sysctl::set_radio(&r, on);
                    }
                    if page && on {
                        // paired devices reconnect a moment after the radio comes up
                        std::thread::sleep(std::time::Duration::from_millis(1500));
                        let devs = sysctl::bt_paired();
                        st.lock().unwrap().bt_devs = Some(devs);
                    }
                });
            }
            ID_BT_TEXT => self.open_page(Page::Bluetooth),
            ID_POWER_TEXT => self.open_page(Page::Power),
            ID_DISPLAY_TEXT => self.open_page(Page::Display),
            ID_SOUND_TEXT => self.open_page(Page::Sound),
            ID_BACK => self.page = Page::Main,
            ID_FOOTER => {
                return Cmd::Launch(
                    match self.page {
                        Page::Bluetooth => "ms-settings:bluetooth",
                        Page::Power => "ms-settings:powersleep",
                        Page::Display => "ms-settings:display",
                        Page::AirDrop => "ms-settings:crossdevice",
                        _ => "ms-settings:sound",
                    }
                    .into(),
                )
            }
            id if (ID_PM..ID_PM + 3).contains(&id) => {
                sysctl::set_power_mode((id - ID_PM) as usize);
                self.power = sysctl::power_mode();
                self.work(|st| {
                    let saver = sysctl::power_saver();
                    LAST_SAVER.store(saver, std::sync::atomic::Ordering::Relaxed);
                    st.lock().unwrap().saver = Some(saver);
                });
            }
            id if (ID_OUT..ID_OUT + MAX_ROWS as u32).contains(&id) => {
                let i = (id - ID_OUT) as usize;
                let target = {
                    let mut s = self.st.lock().unwrap();
                    let Some(outs) = s.outputs.as_mut() else { return Cmd::None };
                    let Some(t) = outs.get(i).map(|o| o.id.clone()) else { return Cmd::None };
                    // tick it at once; the worker reads back what Windows actually did
                    for (j, o) in outs.iter_mut().enumerate() {
                        o.default = j == i;
                    }
                    t
                };
                self.work(move |st| {
                    sysctl::set_audio_output(&target);
                    let outs = sysctl::audio_outputs();
                    let vol = sysctl::volume();
                    let mut s = st.lock().unwrap();
                    s.outputs = Some(outs);
                    s.volume = vol;
                });
            }
            // connecting goes through Windows for now: the row opens the Bluetooth page of Settings
            id if (ID_BT_DEV..ID_BT_DEV + MAX_ROWS as u32).contains(&id) => return Cmd::Launch("ms-settings:bluetooth".into()),
            ID_DARK => {
                self.dark = !self.dark;
                let d = self.dark;
                std::thread::spawn(move || sysctl::set_dark(d));
            }
            ID_POWER_DOT => {
                self.power = (sysctl::power_mode() + 1) % 3;
                sysctl::set_power_mode(self.power);
                self.power = sysctl::power_mode();
                self.work(|st| {
                    let saver = sysctl::power_saver();
                    LAST_SAVER.store(saver, std::sync::atomic::Ordering::Relaxed);
                    st.lock().unwrap().saver = Some(saver);
                });
            }
            // Windows has no supported call that switches Energy Saver on or off, so the tile opens its page
            ID_SAVER_DOT | ID_SAVER_TEXT => return Cmd::Launch("ms-settings:batterysaver".into()),
            ID_QUICK_CALC => return Cmd::Launch("calc.exe".into()),
            ID_QUICK_SHOT => return Cmd::Launch("goldenglass:screenshot".into()),
            ID_QUICK_CLOCK => {
                crate::airdrop::start();
                self.open_page(Page::AirDrop);
            }
            ID_AIRDROP_TOGGLE => {
                crate::airdrop::toggle();
            }
            ID_AIRDROP_COPY => {
                if let Some(u) = crate::airdrop::url() {
                    return Cmd::Copy(u);
                }
            }
            ID_AIRDROP_FOLDER => crate::airdrop::open_folder(),
            ID_AIRDROP_NEARBY => crate::airdrop::open_nearby_settings(),
            ID_AIRDROP_BT => crate::airdrop::open_bluetooth_transfer(),
            ID_AIRDROP_RENAME => crate::airdrop::prompt_rename(),
            ID_AIRDROP_EXTRAS => {
                self.airdrop_extras = !self.airdrop_extras;
            }
            id if (ID_AIRDROP_PEER..ID_AIRDROP_PEER + 16).contains(&id) => {
                let idx = (id - ID_AIRDROP_PEER) as usize;
                if let Some(peer) = crate::airdrop::peers().get(idx) {
                    crate::airdrop::pick_and_send_to_peer(peer.id.clone());
                }
            }
            ID_QUICK_WINSET => return Cmd::Launch("ms-settings:".into()),
            ID_EDIT_CONTROLS => return Cmd::Settings,
            ID_PREV | ID_PLAY | ID_NEXT => self.media_cmd(id),
            _ => {}
        }
        Cmd::None
    }

    fn draw(&mut self, ui: &mut Ui) -> f32 {
        let arc = self.st.clone();
        let st = arc.lock().unwrap();
        match self.page {
            Page::Main => self.draw_main(ui, &st),
            Page::Power => self.draw_power(ui, &st),
            Page::Sound => self.draw_sound(ui, &st),
            Page::Display => self.draw_display(ui, &st),
            Page::Bluetooth => self.draw_bluetooth(ui, &st),
            Page::AirDrop => self.draw_airdrop(ui),
        }
    }
}

impl ControlCenter {
    fn draw_main(&mut self, ui: &mut Ui, st: &State) -> f32 {
        let w = ui.w; // 312.0
        let gap = 12.0;
        let col = (w - gap) / 2.0; // 150.0
        // Respect the user's configured "Tom do vidro" and "Appearance" polarity
        let cfg = crate::config::Config::load();
        let dark = cfg.is_dark(crate::sysctl::dark());
        let user_tint = cfg.dock_tint_rgba(dark);
        let (tint, a0, a1) = match user_tint {
            Some(t) => (t, 0x12, 0x06),
            None => if dark { ((0x1C, 0x2E, 0x46, 0x36), 0x24, 0x10) } else { ((0xF4, 0xF7, 0xFC, 0x6E), 0x4A, 0x2E) },
        };
        // Compute readable foreground polarity from both Appearance mode and user's DockTint luminance
        let effective_dark = if let Some((r, g, b, a)) = user_tint {
            if a >= 60 {
                let lum = 0.299 * r as f32 + 0.587 * g as f32 + 0.114 * b as f32;
                lum < 150.0
            } else {
                dark
            }
        } else {
            dark
        };
        let fg = |a: u8| if effective_dark { (255u8, 255u8, 255u8, a) } else { (18u8, 20u8, 26u8, a) };
        let fg_sub = |a: u8| if effective_dark { (235u8, 238u8, 245u8, a) } else { (45u8, 50u8, 62u8, a) };
        let mut tip: Option<&'static str> = None;

        // Top row:
        // Left: Wi-Fi stadium pill + 2 large floating circular toggles (Bluetooth & Power Mode)
        // Right: Media card matching exact combined height of the left column
        let pill_h = 62.0;
        let circle_d = (col - gap) / 2.0; // 69.0
        let left_h = pill_h + gap + circle_d; // 143.0

        // Wi-Fi stadium pill
        ui.glass_pill(0.0, 0.0, col, pill_h, pill_h / 2.0, tint, a0, a1);
        let wifi_sub = st.wifi_sub.clone();
        if tahoe_pill_toggle(ui, 9.0, 0.0, col - 18.0, pill_h, 44.0, '\u{E701}', "Wi-Fi", Some(&wifi_sub), st.wifi_on == Some(true), ID_WIFI_DOT, ID_WIFI_TEXT, effective_dark) {
            tip = Some("Ligar/desligar ou abrir redes Wi-Fi");
        }

        // Two large floating circles directly below Wi-Fi: Bluetooth + Power Mode
        let cy_row = pill_h + gap;
        let bt_on = st.bt == Some(true);
        if tahoe_circle_btn(ui, ID_BT_DOT, ID_BT_TEXT, 0.0, cy_row, circle_d, '\u{E702}', bt_on, tint, effective_dark) {
            tip = Some("Bluetooth (ligar/desligar ou dispositivos)");
        }
        let pg = match self.power {
            0 => '\u{EC0A}',
            _ => '\u{E945}',
        };
        let p_on = self.power != 1 || st.saver.unwrap_or(self.saver);
        if tahoe_circle_btn(ui, ID_POWER_DOT, ID_POWER_TEXT, circle_d + gap, cy_row, circle_d, pg, p_on, tint, effective_dark) {
            tip = Some("Modo de Energia / Desempenho");
        }

        // Right: Now Playing Liquid Glass card (artwork top-left, full-width title/artist below)
        let rx = col + gap;
        ui.glass_pill(rx, 0.0, col, left_h, 28.0, tint, a0, a1);
        let (ax, ay, art_sz) = (rx + 14.0, 14.0, 46.0);
        ui.fill(ax, ay, art_sz, art_sz, 11.0, fg(0x22));
        if let Some(m) = &st.media {
            if let Some(a) = &m.art {
                let side = a.width().min(a.height()) as f32;
                let (sw, sh) = (art_sz * a.width() as f32 / side, art_sz * a.height() as f32 / side);
                ui.image_rounded(a, ax - (sw - art_sz) / 2.0, ay - (sh - art_sz) / 2.0, sw, sh, (ax, ay, art_sz, art_sz), 11.0);
            } else {
                ui.glyph(ax + art_sz / 2.0, ay + art_sz / 2.0, '\u{E8D6}', 20.0, fg(0xDD));
            }
            let tw = col - 28.0;
            ui.text(ax, ay + art_sz + 8.0, &m.title, 13.0, 600, fg(0xFA), tw);
            ui.text(ax, ay + art_sz + 26.0, &m.artist, 11.0, 400, fg_sub(0xCC), tw);
        } else {
            ui.glyph(ax + art_sz / 2.0, ay + art_sz / 2.0, '\u{E8D6}', 20.0, fg(0x99));
            ui.text(ax, ay + art_sz + 12.0, crate::i18n::t("Nothing Playing"), 12.0, 500, fg_sub(0xC0), col - 28.0);
        }
        // Media transport controls along the bottom of the card
        let playing = st.media.as_ref().is_some_and(|m| m.playing);
        let ctrl_w = 3.0 * 32.0 + 2.0 * 8.0;
        let mut bx = rx + (col - ctrl_w) / 2.0;
        let by = left_h - 36.0;
        for (id, g, size, label) in [
            (ID_PREV, '\u{E892}', 13.0, "Faixa anterior"),
            (ID_PLAY, if playing { '\u{E769}' } else { '\u{E768}' }, 17.0, if playing { "Pausar mídia" } else { "Reproduzir mídia" }),
            (ID_NEXT, '\u{E893}', 13.0, "Próxima faixa"),
        ] {
            if ui.hit(id, bx, by, 32.0, 28.0) {
                ui.fill(bx, by, 32.0, 28.0, 14.0, fg(0x22));
                tip = Some(label);
            }
            ui.glyph(bx + 16.0, by + 14.0, g, size, fg(0xFF));
            bx += 40.0;
        }
        let mut y = left_h + gap;

        // Second row: Dark Mode stadium pill (left) + 2 large floating circles (right)
        let r2_h = 66.0;
        ui.glass_pill(0.0, y, col, r2_h, r2_h / 2.0, tint, a0, a1);
        if tahoe_pill_toggle(
            ui, 10.0, y, col - 20.0, r2_h, 40.0, '\u{E708}',
            crate::i18n::t("Dark Mode"), None,
            self.dark, ID_DARK, ID_DARK, effective_dark,
        ) {
            tip = Some("Alternar tema claro / escuro");
        }

        let saver_on = st.saver_tile.unwrap_or(st.saver.unwrap_or(self.saver));
        let r2_gap = col - 2.0 * r2_h; // 18.0
        if tahoe_circle_btn(ui, ID_SAVER_DOT, ID_SAVER_TEXT, rx, y, r2_h, '\u{EC0A}', saver_on, tint, effective_dark) {
            tip = Some("Economia de Energia");
        }
        if tahoe_circle_btn(ui, ID_DISPLAY_TEXT, ID_DISPLAY_TEXT, rx + r2_h + r2_gap, y, r2_h, '\u{E7F4}', false, tint, effective_dark) {
            tip = Some("Configurações de Tela e Monitores");
        }
        y += r2_h + gap;

        // Display & Sound full-width Liquid Glass stadium slider pills
        let ext = st.monitors.as_ref().and_then(|m| m.first()).map(|m| m.level as f32 / 100.0);
        let sh = 66.0;
        for (id, text_id, title, v, is_sound) in [
            (ID_BRIGHT, ID_DISPLAY_TEXT, "Display", st.brightness.or(ext), false),
            (ID_VOL, ID_SOUND_TEXT, "Sound", st.volume, true),
        ] {
            if id == ID_BRIGHT && v.is_none() && st.monitors.is_some() {
                continue;
            }
            ui.glass_pill(0.0, y, w, sh, sh / 2.0, tint, a0, a1);
            if ui.hit(text_id, 14.0, y + 4.0, w - 56.0, 22.0) {
                ui.fill(14.0, y + 4.0, w - 56.0, 22.0, 9.0, fg(0x16));
                tip = Some(if is_sound { "Abrir dispositivos de saída de áudio" } else { "Abrir controles de tela e brilho" });
            }
            ui.text(20.0, y + 10.0, crate::i18n::t(title), 13.0, 600, fg(0xFA), 0.0);
            let v = self.drag.filter(|d| d.0 == id).map(|d| d.1).or(v).unwrap_or(0.0);
            let bar_y = y + 41.0;
            let bar_x = 42.0;
            let bar_w = if is_sound { w - bar_x - 76.0 } else { w - bar_x - 42.0 };
            let left_g = if is_sound { '\u{E992}' } else { '\u{E706}' };
            let right_g = if is_sound { vol_glyph(v.max(0.7)) } else { '\u{E706}' };
            ui.glyph(24.0, bar_y + 3.5, left_g, 11.0, fg_sub(0xE0));
            if tahoe_slider(ui, id, bar_x, bar_y, bar_w, v, effective_dark) {
                tip = Some(if is_sound { "Ajustar volume do sistema" } else { "Ajustar brilho da tela" });
            }
            ui.glyph(bar_x + bar_w + 18.0, bar_y + 3.5, right_g, 15.0, fg(0xF8));
            if is_sound {
                // Small circular Audio Output button on the right edge (opens Sound page)
                let bx = w - 16.0 - 28.0;
                let by = bar_y + 3.5 - 14.0;
                let hov = ui.hit(ID_SOUND_TEXT, bx, by, 28.0, 28.0);
                if hov { tip = Some("Escolher saída de áudio"); }
                ui.circle(bx + 14.0, by + 14.0, 14.0, fg(if hov { 0x36 } else { 0x1E }));
                ui.glyph(bx + 14.0, by + 14.0, '\u{E7F6}', 12.0, fg(0xFA));
            }
            y += sh + gap;
        }

        // Bottom quick-action row: 4 large floating Liquid Glass circles
        let qd = 66.0;
        let qgap = (w - 4.0 * qd) / 3.0; // 16.0
        for (i, (id, g, qtip)) in [
            (ID_QUICK_WINSET, '\u{E713}', "Configurações do Windows"),
            (ID_QUICK_CALC, '\u{E8EF}', "Abrir Calculadora"),
            (ID_QUICK_CLOCK, '\u{E72D}', "AirDrop (Wi-Fi / QR Code / Nearby)"),
            (ID_QUICK_SHOT, '\u{E722}', "Captura de Tela"),
        ]
        .iter()
        .enumerate()
        {
            let qx = i as f32 * (qd + qgap);
            if tahoe_quick_circle(ui, *id, qx, y, qd, *g, tint, effective_dark) {
                tip = Some(*qtip);
            }
        }
        y += qd + gap;

        // Centered floating pill: "Editar Controles"
        let lbl = crate::i18n::t("Edit Controls");
        let bw = (ui.text_w(lbl, 12.5, 600) + 34.0).clamp(138.0, w);
        let bx = (w - bw) / 2.0;
        let bh = 34.0;
        ui.glass_pill(bx, y, bw, bh, bh / 2.0, tint, a0, a1);
        if ui.hit(ID_EDIT_CONTROLS, bx, y, bw, bh) {
            ui.fill(bx, y, bw, bh, bh / 2.0, fg(0x1E));
            tip = Some("Abrir Configurações do Golden Glass");
        }
        let tw = ui.text_w(lbl, 12.5, 600);
        ui.text_mid(bx + (bw - tw) / 2.0, y + bh / 2.0, lbl, 12.5, 600, fg(0xFA), bw - 12.0);
        y += bh + 6.0;

        // Hover legend tooltip pill (fixed slot height so Control Center never resizes on hover)
        if let Some(t) = tip {
            let tw = ui.text_w(t, 11.0, 500) + 20.0;
            let tx = ((w - tw) / 2.0).max(0.0);
            ui.fill(tx, y, tw.min(w), 22.0, 11.0, if effective_dark { (20, 22, 28, 0xDF) } else { (255, 255, 255, 0xEC) });
            ui.text_mid(tx + 10.0, y + 11.0, t, 11.0, 500, fg(0xF5), w - 20.0);
        }
        y + 24.0
    }

    fn draw_airdrop(&mut self, ui: &mut Ui) -> f32 {
        let w = ui.w;
        let mut y = header(ui, "AirDrop");
        let on = crate::airdrop::is_running();
        let dark = self.dark;
        let pill_h = 44.0;
        let hov = ui.hit(ID_AIRDROP_TOGGLE, 0.0, y, w, pill_h);
        let bg = if on {
            (crate::flyout::ACCENT.0, crate::flyout::ACCENT.1, crate::flyout::ACCENT.2, if hov { 0xEE } else { 0xDC })
        } else {
            ink(if hov { 0x26 } else { 0x16 })
        };
        ui.fill(0.0, y, w, pill_h, 12.0, bg);
        ui.glyph(24.0, y + pill_h / 2.0, '\u{E72D}', 17.0, if on { white(0xFF) } else { ink(0xFF) });
        let lbl = if on { "AirDrop Wi-Fi ativo" } else { "Ativar AirDrop Wi-Fi" };
        ui.text_mid(46.0, y + pill_h / 2.0, lbl, 13.0, 600, if on { white(0xFF) } else { ink(0xFF) }, w - 60.0);
        y += pill_h + 12.0;

        if on {
            let peers = crate::airdrop::peers();
            if !peers.is_empty() {
                let hdr = format!("DISPOSITIVOS PRÓXIMOS ({})", peers.len());
                ui.text(2.0, y, &hdr, 10.5, 700, ink(0xC0), w - 4.0);
                y += 18.0;
                for (i, peer) in peers.iter().take(16).enumerate() {
                    let rh = 52.0;
                    let rhov = ui.hit(ID_AIRDROP_PEER + i as u32, 0.0, y, w, rh);
                    let card_bg = if dark {
                        if rhov { (52, 58, 72, 0xF2) } else { (40, 44, 54, 0xEA) }
                    } else if rhov {
                        (255, 255, 255, 0xF6)
                    } else {
                        (255, 255, 255, 0xE6)
                    };
                    let border_col = (
                        crate::flyout::ACCENT.0,
                        crate::flyout::ACCENT.1,
                        crate::flyout::ACCENT.2,
                        if rhov { 0xF0 } else { 0x90 },
                    );
                    ui.fill(0.0, y, w, rh, 12.0, card_bg);
                    ui.outline(0.0, y, w, rh, 12.0, if rhov { 1.8 } else { 1.2 }, border_col);

                    let glyph = if peer.kind == "pc" { '\u{E7F4}' } else { '\u{E8EA}' };
                    ui.circle(24.0, y + rh / 2.0, 15.0, (crate::flyout::ACCENT.0, crate::flyout::ACCENT.1, crate::flyout::ACCENT.2, 0xFF));
                    ui.glyph(24.0, y + rh / 2.0, glyph, 14.0, white(0xFF));
                    // Green online indicator dot
                    ui.circle(34.5, y + rh / 2.0 + 10.5, 4.5, if dark { (40, 44, 54, 0xFF) } else { (255, 255, 255, 0xFF) });
                    ui.circle(34.5, y + rh / 2.0 + 10.5, 3.0, (52, 199, 89, 0xFF));

                    let send_w = 56.0;
                    let send_h = 26.0;
                    let send_x = w - send_w - 10.0;
                    let send_y = y + (rh - send_h) / 2.0;
                    ui.fill(
                        send_x,
                        send_y,
                        send_w,
                        send_h,
                        8.0,
                        (crate::flyout::ACCENT.0, crate::flyout::ACCENT.1, crate::flyout::ACCENT.2, if rhov { 0xFF } else { 0xE6 }),
                    );
                    ui.text_mid(send_x + 11.0, send_y + send_h / 2.0, "Enviar", 11.0, 700, white(0xFF), send_w - 12.0);

                    let name_col = if dark { white(0xFF) } else { (16, 18, 24, 0xFF) };
                    let sub_col = if dark { (186, 194, 210, 0xFF) } else { (78, 86, 102, 0xFF) };
                    ui.text_mid(48.0, y + 19.0, &peer.name, 13.0, 700, name_col, w - send_w - 66.0);
                    ui.text_mid(48.0, y + 35.0, &peer.ip, 10.5, 500, sub_col, w - send_w - 66.0);
                    y += rh + 8.0;
                }
            } else {
                y += note(ui, y, w, "Procurando celulares e PCs com Golden Glass AirDrop na rede…");
            }
            if let Some(t) = crate::airdrop::transfer() {
                let card_h = 54.0;
                ui.fill(0.0, y, w, card_h, 12.0, ink(0x16));
                let verb = if t.finished {
                    if t.ok { "Concluído" } else { "Falha" }
                } else if t.sending {
                    "Enviando"
                } else {
                    "Recebendo"
                };
                let arrow = if t.sending { "→" } else { "←" };
                let head = format!("{verb} {arrow} {}", t.peer_name);
                let pct_txt = format!("{}%", t.pct);
                let pct_w = ui.text_w(&pct_txt, 12.0, 700);
                let bar_color = if t.finished && !t.ok {
                    (255, 69, 58, 0xFF)
                } else if t.finished && t.ok {
                    (52, 199, 89, 0xFF)
                } else {
                    (crate::flyout::ACCENT.0, crate::flyout::ACCENT.1, crate::flyout::ACCENT.2, 0xFF)
                };
                ui.text(10.0, y + 7.0, &head, 11.5, 600, ink(0xF6), w - pct_w - 26.0);
                ui.text(w - 10.0 - pct_w, y + 7.0, &pct_txt, 12.0, 700, bar_color, pct_w + 4.0);
                let sub = if let Some(err) = &t.error {
                    err.clone()
                } else {
                    format!(
                        "{} · {} / {}",
                        t.file_name,
                        crate::airdrop::format_bytes(t.done),
                        crate::airdrop::format_bytes(t.total)
                    )
                };
                ui.text(10.0, y + 23.0, &sub, 10.5, 400, ink(0xB8), w - 20.0);
                let track_x = 10.0;
                let track_y = y + 41.0;
                let track_w = w - 20.0;
                let track_h = 5.0;
                ui.fill(track_x, track_y, track_w, track_h, 2.5, ink(0x28));
                let fill_w = (track_w * (t.pct as f32 / 100.0)).max(if t.pct > 0 { 5.0 } else { 0.0 });
                if fill_w > 0.0 {
                    ui.fill(track_x, track_y, fill_w.min(track_w), track_h, 2.5, bar_color);
                }
                y += card_h + 8.0;
            } else if let Some(st) = crate::airdrop::status_msg() {
                y += note(ui, y, w, &st);
            }
        } else {
            y += note(ui, y, w, "Ative para procurar dispositivos e trocar arquivos pela rede Wi-Fi.");
        }

        // Essential compact rows
        let rec = crate::airdrop::received();
        let rec_lbl = if rec.is_empty() {
            "Abrir pasta recebidos".to_string()
        } else {
            format!("Abrir recebidos ({})", rec.len())
        };
        let my_name = crate::airdrop::device_name();
        let rename_lbl = format!("Nome: {my_name} (Renomear)");
        for (id, g, text) in [
            (ID_AIRDROP_RENAME, '\u{E8AC}', rename_lbl.as_str()),
            (ID_AIRDROP_FOLDER, '\u{E8B7}', rec_lbl.as_str()),
        ] {
            let rh = 34.0;
            let rhov = ui.hit(id, 0.0, y, w, rh);
            if rhov {
                ui.fill(0.0, y, w, rh, 8.0, ink(0x1E));
            }
            ui.glyph(18.0, y + rh / 2.0, g, 14.0, ink(0xEE));
            ui.text_mid(38.0, y + rh / 2.0, text, 12.0, 500, ink(0xF2), w - 46.0);
            y += rh + 2.0;
        }
        y += 6.0;

        // Toggle button for extra fallback options (QR Code, Windows Nearby Share, Bluetooth, Settings)
        let ext_h = 38.0;
        let ehov = ui.hit(ID_AIRDROP_EXTRAS, 0.0, y, w, ext_h);
        ui.fill(0.0, y, w, ext_h, 10.0, ink(if ehov { 0x26 } else { 0x14 }));
        ui.outline(0.0, y, w, ext_h, 10.0, 1.0, ink(0x28));
        let ext_lbl = if self.airdrop_extras {
            "Ocultar opções extras"
        } else {
            "Nenhum dispositivo encontrado? Habilitar opções extras"
        };
        ui.text_mid(12.0, y + ext_h / 2.0, ext_lbl, 11.2, 600, ink(0xF6), w - 34.0);
        ui.glyph(w - 16.0, y + ext_h / 2.0, if self.airdrop_extras { '\u{E70E}' } else { '\u{E70D}' }, 11.0, ink(0xC0));
        y += ext_h + 8.0;

        if self.airdrop_extras {
            if on {
                if let Some(link) = crate::airdrop::url() {
                    if let Some(mat) = crate::airdrop::qr_matrix(&link) {
                        let n = mat.len();
                        let quiet = 3usize;
                        let total = n + quiet * 2;
                        let qr_px = 132.0;
                        let cell = qr_px / total as f32;
                        let qx = (w - qr_px) / 2.0;
                        ui.fill(qx, y, qr_px, qr_px, 12.0, (255, 255, 255, 255));
                        for (r, row) in mat.iter().enumerate() {
                            for (c, &dark_c) in row.iter().enumerate() {
                                if dark_c {
                                    ui.fill(
                                        qx + (c + quiet) as f32 * cell,
                                        y + (r + quiet) as f32 * cell,
                                        cell + 0.3,
                                        cell + 0.3,
                                        0.0,
                                        (16, 18, 24, 255),
                                    );
                                }
                            }
                        }
                        y += qr_px + 8.0;
                    }
                    let uh = 28.0;
                    let uhov = ui.hit(ID_AIRDROP_COPY, 0.0, y, w, uh);
                    ui.fill(0.0, y, w, uh, 8.0, ink(if uhov { 0x22 } else { 0x10 }));
                    let utw = ui.text_w(&link, 11.0, 500).min(w - 20.0);
                    ui.text_mid((w - utw) / 2.0, y + uh / 2.0, &link, 11.0, 500, ink(0xEE), w - 20.0);
                    y += uh + 6.0;
                    y += note(ui, y, w, "Aponte a câmera do celular no mesmo Wi-Fi.");
                }
            }
            for (id, g, text) in [
                (ID_AIRDROP_NEARBY, '\u{E898}', "Compartilhamento por Proximidade (Windows)"),
                (ID_AIRDROP_BT, '\u{E702}', "Enviar / Receber via Bluetooth"),
            ] {
                let rh = 34.0;
                let rhov = ui.hit(id, 0.0, y, w, rh);
                if rhov {
                    ui.fill(0.0, y, w, rh, 8.0, ink(0x1E));
                }
                ui.glyph(18.0, y + rh / 2.0, g, 14.0, ink(0xEE));
                ui.text_mid(38.0, y + rh / 2.0, text, 11.8, 500, ink(0xF2), w - 46.0);
                y += rh + 2.0;
            }
            // Clean footer row without dark overflow shadow
            let fh = 34.0;
            let fhov = ui.hit(ID_FOOTER, 0.0, y, w, fh);
            if fhov {
                ui.fill(0.0, y, w, fh, 8.0, ink(0x1E));
            }
            ui.glyph(18.0, y + fh / 2.0, '\u{E713}', 13.5, ink(0xCC));
            ui.text_mid(38.0, y + fh / 2.0, "Configurações de Proximidade…", 11.8, 500, ink(0xE8), w - 46.0);
            y += fh + 4.0;
        }
        y + 4.0
    }

    fn draw_power(&mut self, ui: &mut Ui, st: &State) -> f32 {
        let w = ui.w;
        let mut y = header(ui, crate::i18n::t("Power Mode"));
        for (i, (name, _)) in sysctl::POWER_MODES.iter().enumerate() {
            let g = ['\u{EC0A}', '\u{E83F}', '\u{E945}'][i];
            y += choice_row(ui, ID_PM + i as u32, y, w, g, crate::i18n::t(name), None, self.power == i);
        }
        if st.saver.unwrap_or(self.saver) {
            y += 6.0;
            y += ui.text_wrap(10.0, y, crate::i18n::t("Energy Saver is on, so Windows runs at Efficiency until it turns off."), 11.5, 400, ink(0xB8), w - 20.0);
        }
        footer(ui, y, w, crate::i18n::t("Power Settings…"))
    }

    fn draw_sound(&mut self, ui: &mut Ui, st: &State) -> f32 {
        let w = ui.w;
        let mut y = header(ui, crate::i18n::t("Sound"));
        let v = self.drag.filter(|d| d.0 == ID_VOL).map(|d| d.1).or(st.volume).unwrap_or(0.0);
        slider(ui, ID_VOL, 10.0, y, SUB_SLIDER_W, v, vol_glyph(v));
        y += 26.0 + 12.0;
        y = section(ui, y, crate::i18n::t("Output"));
        match &st.outputs {
            None => y += note(ui, y, w, crate::i18n::t("Loading…")),
            Some(o) if o.is_empty() => y += note(ui, y, w, crate::i18n::t("No output devices")),
            Some(outs) => {
                for (i, o) in outs.iter().take(MAX_ROWS).enumerate() {
                    let n = o.name.to_lowercase();
                    let g = if ["headphone", "headset", "earbud", "buds", "airpods"].iter().any(|k| n.contains(k)) { '\u{E7F6}' } else { '\u{E767}' };
                    y += choice_row(ui, ID_OUT + i as u32, y, w, g, &o.name, None, o.default);
                }
            }
        }
        footer(ui, y, w, crate::i18n::t("Sound Settings…"))
    }

    fn draw_display(&mut self, ui: &mut Ui, st: &State) -> f32 {
        let w = ui.w;
        let mut y = header(ui, crate::i18n::t("Display"));
        let lh = ui.line_h(11.5, 600);
        let mut any = false;
        if let Some(b) = st.brightness {
            any = true;
            ui.text(10.0, y, crate::i18n::t("Built-in Display"), 11.5, 600, ink(0xB8), w - 20.0);
            y += lh + 4.0;
            let v = self.drag.filter(|d| d.0 == ID_BRIGHT).map(|d| d.1).unwrap_or(b);
            slider(ui, ID_BRIGHT, 10.0, y, SUB_SLIDER_W, v, '\u{E706}');
            y += 26.0 + 10.0;
        }
        for (i, m) in st.monitors.iter().flatten().take(MAX_ROWS).enumerate() {
            any = true;
            let id = ID_MON + i as u32;
            ui.text(10.0, y, &m.name, 11.5, 600, ink(0xB8), w - 20.0);
            y += lh + 4.0;
            let v = self.drag.filter(|d| d.0 == id).map(|d| d.1).unwrap_or(m.level as f32 / 100.0);
            slider(ui, id, 10.0, y, SUB_SLIDER_W, v, '\u{E706}');
            y += 26.0 + 10.0;
        }
        if !any {
            let msg = if st.monitors.is_none() { "Looking for displays…" } else { "This display's brightness can't be changed from Windows (DDC/CI is off or unsupported)." };
            y += note(ui, y, w, crate::i18n::t(msg));
        }
        // dark mode lives here too, as a switch row
        y += 2.0;
        let rh = 32.0;
        ui.row(ID_DARK, 0.0, y, w, rh);
        ui.glyph(22.0, y + rh / 2.0, '\u{E708}', 13.0, ink(0xF2));
        ui.text_mid(42.0, y + rh / 2.0, crate::i18n::t("Dark Mode"), 12.5, 500, ink(0xF2), w - 42.0 - 52.0);
        ui.switch(ID_DARK, w - 10.0 - 36.0, y + (rh - 20.0) / 2.0, self.dark);
        y += rh;
        footer(ui, y, w, crate::i18n::t("Display Settings…"))
    }

    fn draw_bluetooth(&mut self, ui: &mut Ui, st: &State) -> f32 {
        let w = ui.w;
        let mut y = header(ui, crate::i18n::t("Bluetooth"));
        if let Some(on) = st.bt {
            ui.switch(ID_BT_DOT, w - 10.0 - 36.0, 4.0, on);
        }
        match st.bt {
            None if st.bt_looked => y += note(ui, y, w, crate::i18n::t("No Bluetooth adapter found.")),
            None => y += note(ui, y, w, crate::i18n::t("Loading…")),
            Some(false) => y += note(ui, y, w, crate::i18n::t("Bluetooth is off.")),
            Some(true) => {
                y = section(ui, y, crate::i18n::t("My Devices"));
                let batt = crate::wireless::devices().0;
                match &st.bt_devs {
                    None => y += note(ui, y, w, crate::i18n::t("Looking for devices…")),
                    Some(d) if d.is_empty() => y += note(ui, y, w, crate::i18n::t("No paired devices")),
                    Some(devs) => {
                        for (i, d) in devs.iter().take(MAX_ROWS).enumerate() {
                            let mut sub = crate::i18n::t(if d.connected { "Connected" } else { "Not Connected" }).to_string();
                            let n = d.name.to_lowercase();
                            if let Some(b) = batt.iter().find(|b| b.known && { let bn = b.name.to_lowercase(); bn.contains(&n) || n.contains(&bn) }) {
                                sub = format!("{sub} · {}%", b.level);
                            }
                            let g = if ["headphone", "headset", "earbud", "buds", "airpods"].iter().any(|k| n.contains(k)) {
                                '\u{E7F6}'
                            } else if n.contains("mouse") || n.contains("mx ") {
                                '\u{E962}'
                            } else if n.contains("keyboard") || n.contains("keys") {
                                '\u{E765}'
                            } else if n.contains("controller") || n.contains("gamepad") {
                                '\u{E7FC}'
                            } else {
                                '\u{E702}'
                            };
                            y += choice_row(ui, ID_BT_DEV + i as u32, y, w, g, &d.name, Some(&sub), d.connected);
                        }
                    }
                }
            }
        }
        footer(ui, y, w, crate::i18n::t("Bluetooth Settings…"))
    }
}

fn vol_glyph(v: f32) -> char {
    if v <= 0.001 {
        '\u{E74F}'
    } else if v < 0.34 {
        '\u{E993}'
    } else if v < 0.67 {
        '\u{E994}'
    } else {
        '\u{E995}'
    }
}

/// Back chevron and the page title; returns where the page's content starts.
fn header(ui: &mut Ui, title: &str) -> f32 {
    if ui.hit(ID_BACK, 0.0, 0.0, 28.0, 28.0) {
        ui.circle(14.0, 14.0, 14.0, ink(0x16));
    }
    ui.glyph(14.0, 14.0, '\u{E76B}', 11.0, ink(0xF2));
    ui.text_mid(32.0, 14.0, title, 13.5, 600, ink(0xF2), 0.0);
    36.0
}

fn section(ui: &mut Ui, y: f32, label: &str) -> f32 {
    ui.text(10.0, y, label, 11.5, 600, ink(0xB0), 0.0);
    y + ui.line_h(11.5, 600) + 4.0
}

fn note(ui: &mut Ui, y: f32, w: f32, msg: &str) -> f32 {
    ui.text_wrap(10.0, y, msg, 11.5, 400, ink(0xB8), w - 20.0) + 6.0
}

/// A row with a round icon (blue when chosen or connected), a name, an optional status line and a check.
#[allow(clippy::too_many_arguments)]
fn choice_row(ui: &mut Ui, id: u32, y: f32, w: f32, g: char, title: &str, sub: Option<&str>, on: bool) -> f32 {
    let h = if sub.is_some() { 42.0 } else { 36.0 };
    ui.row(id, 0.0, y, w, h);
    let cy = y + h / 2.0;
    ui.circle(24.0, cy, 13.0, if on { ACCENT4 } else { ink(0x18) });
    ui.glyph(24.0, cy, g, 12.0, if on { white(0xFF) } else { ink(0xEC) });
    let tx = 46.0;
    let tw = w - tx - 30.0;
    match sub {
        Some(s) => {
            let (h1, h2) = (ui.line_h(12.5, 500), ui.line_h(11.0, 400));
            let ty = cy - (h1 + h2) / 2.0;
            ui.text(tx, ty, title, 12.5, 500, ink(0xF2), tw);
            ui.text(tx, ty + h1, s, 11.0, 400, ink(0xB8), tw);
        }
        None => {
            ui.text_mid(tx, cy, title, 12.5, 500, ink(0xF2), tw);
        }
    }
    if on && sub.is_none() {
        ui.glyph(w - 16.0, cy, '\u{E73E}', 11.0, ink(0xF2));
    }
    h
}

/// Divider and the "X Settings…" link at the bottom of a page; returns the content height.
fn footer(ui: &mut Ui, y: f32, w: f32, label: &str) -> f32 {
    ui.fill(6.0, y + 5.0, w - 12.0, 1.0, 0.0, ink(0x1A));
    let ry = y + 10.0;
    ui.row(ID_FOOTER, 0.0, ry, w, 28.0);
    ui.text_mid(10.0, ry + 14.0, label, 12.5, 400, ink(0xF0), w - 20.0);
    ry + 28.0
}

/// Stadium pill toggle matching macOS Tahoe 26: solid white circle with blue icon when ON.
#[allow(clippy::too_many_arguments)]
fn tahoe_pill_toggle(ui: &mut Ui, x: f32, y: f32, w: f32, h: f32, d: f32, g: char, title: &str, sub: Option<&str>, on: bool, dot_id: u32, text_id: u32, dark: bool) -> bool {
    let cy = y + h / 2.0;
    let r = d / 2.0;
    let h_text = ui.hit(text_id, x, y, w, h);
    let h_dot = ui.hit(dot_id, x, cy - r, d, d);
    let fg = |a: u8| if dark { (255u8, 255u8, 255u8, a) } else { (18u8, 20u8, 26u8, a) };
    let fg_sub = |a: u8| if dark { (220u8, 226u8, 236u8, a) } else { (48u8, 54u8, 66u8, a) };
    if on {
        ui.circle(x + r, cy, r, if dark { white(0xFF) } else { ACCENT4 });
        ui.glyph(x + r, cy, g, if d >= 42.0 { 18.0 } else { 16.0 }, if dark { ACCENT4 } else { white(0xFF) });
    } else {
        ui.circle(x + r, cy, r, fg(0x20));
        ui.glyph(x + r, cy, g, if d >= 42.0 { 18.0 } else { 16.0 }, fg(0xF5));
    }
    let tx = x + d + 10.0;
    let tw = (w - (tx - x)).max(0.0);
    if let Some(s) = sub {
        let (h1, h2) = (ui.line_h(13.0, 600), ui.line_h(11.0, 400));
        let ty = cy - (h1 + h2) / 2.0;
        ui.text(tx, ty, title, 13.0, 600, fg(0xFA), tw);
        ui.text(tx, ty + h1, s, 11.0, 400, fg_sub(0xD4), tw);
    } else {
        ui.text_mid(tx, cy, title, 12.5, 600, fg(0xFA), tw);
    }
    h_text || h_dot
}

/// Large floating Liquid Glass circle toggle: solid white/accent disc when ON.
#[allow(clippy::too_many_arguments)]
fn tahoe_circle_btn(ui: &mut Ui, dot_id: u32, text_id: u32, x: f32, y: f32, d: f32, g: char, on: bool, tint: (u8, u8, u8, u8), dark: bool) -> bool {
    let r = d / 2.0;
    let hov = ui.hit(text_id, x, y, d, d);
    let hdot = ui.hit(dot_id, x, y, d, d);
    let fg = |a: u8| if dark { (255u8, 255u8, 255u8, a) } else { (18u8, 20u8, 26u8, a) };
    if on {
        ui.circle(x + r, y + r, r, if dark { white(0xFF) } else { ACCENT4 });
        ui.glyph(x + r, y + r, g, 24.0, if dark { ACCENT4 } else { white(0xFF) });
    } else {
        ui.glass_pill(x, y, d, d, r, tint, if dark { 0x36 } else { 0x48 }, if dark { 0x24 } else { 0x2E });
        if hov {
            ui.circle(x + r, y + r, r, fg(0x1C));
        }
        ui.glyph(x + r, y + r, g, 23.0, fg(0xFA));
    }
    hov || hdot
}

fn tahoe_quick_circle(ui: &mut Ui, id: u32, x: f32, y: f32, d: f32, g: char, tint: (u8, u8, u8, u8), dark: bool) -> bool {
    let r = d / 2.0;
    let hov = ui.hit(id, x, y, d, d);
    let fg = |a: u8| if dark { (255u8, 255u8, 255u8, a) } else { (18u8, 20u8, 26u8, a) };
    ui.glass_pill(x, y, d, d, r, tint, if dark { 0x38 } else { 0x48 }, if dark { 0x26 } else { 0x2E });
    if hov {
        ui.circle(x + r, y + r, r, fg(0x1E));
    }
    ui.glyph(x + r, y + r, g, 22.0, fg(0xFA));
    hov
}

/// Sleek Tahoe 26 / Golden Gate 27 horizontal slider bar inside the glass pill.
fn tahoe_slider(ui: &mut Ui, id: u32, x: f32, y: f32, w: f32, v: f32, dark: bool) -> bool {
    let h = 8.0;
    let r = h / 2.0;
    let hov = ui.hit(id, x, y - 11.0, w, h + 22.0);
    ui.fill(x, y, w, h, r, if dark { white(0x36) } else { (18, 20, 26, 0x24) });
    let fw = (w * v.clamp(0.0, 1.0)).max(h);
    ui.fill(x, y, fw, h, r, if dark { white(0xFF) } else { ACCENT4 });
    if hov {
        let kx = (x + fw - r).clamp(x + r, x + w - r);
        ui.circle(kx, y + r, r + 2.0, white(0xFF));
        ui.outline(kx - (r + 2.0), y + r - (r + 2.0), (r + 2.0) * 2.0, (r + 2.0) * 2.0, r + 2.0, 0.75, (0, 0, 0, 0x28));
    }
    hov
}

/// macOS slider (used on sub-pages): thick rounded track, crisp white fill that never shrinks below a circle, icon inside on the left.
fn slider(ui: &mut Ui, id: u32, x: f32, y: f32, w: f32, v: f32, g: char) {
    let h = 26.0;
    ui.hit(id, x, y, w, h);
    ui.fill(x, y, w, h, 13.0, ink(0x18));
    ui.outline(x, y, w, h, 13.0, 0.75, ink(0x16));
    let fw = h + (w - h) * v.clamp(0.0, 1.0);
    ui.fill(x, y, fw, h, 13.0, white(0xFF));
    ui.glyph(x + 8.0 + 6.0, y + h / 2.0, g, 12.0, (0x3A, 0x3D, 0x45, 0xFF));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Render every page with this machine's real devices to target/cc_<page>.png
    /// (cargo test --release cc_snapshot -- --ignored --nocapture).
    #[test]
    #[ignore]
    fn cc_snapshot() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let outs = sysctl::audio_outputs();
        let mons = sysctl::monitors();
        let devs = sysctl::bt_paired();
        println!("outputs: {:?}", outs.iter().map(|o| (&o.name, o.default)).collect::<Vec<_>>());
        println!("monitors: {:?}", mons.iter().map(|m| (&m.name, m.level)).collect::<Vec<_>>());
        println!("energy saver: {:?}", sysctl::energy_saver_on());
        println!("bt: {:?}", devs.iter().map(|d| (&d.name, d.connected)).collect::<Vec<_>>());
        for (lang, sfx) in [("en", ""), ("id", "_id")] {
            crate::i18n::set(lang);
            let mut cc = ControlCenter::new();
            {
                let mut s = cc.st.lock().unwrap();
                s.wifi_on = Some(true);
                s.wifi_sub = "Home".into();
                s.bt = Some(true);
                s.bt_looked = true;
                s.volume = sysctl::volume();
                s.brightness = sysctl::brightness().map(|b| b as f32 / 100.0);
                s.saver = Some(false);
                // this machine's Energy Saver, or an off tile where it has none, so the row is always in the picture
                s.saver_tile = sysctl::energy_saver_on().or(Some(false));
                s.monitors = Some(sysctl::monitors());
                s.outputs = Some(sysctl::audio_outputs());
                s.bt_devs = Some(sysctl::bt_paired());
            }
            for (page, name) in [(Page::Main, "main"), (Page::Power, "power"), (Page::Sound, "sound"), (Page::Display, "display"), (Page::Bluetooth, "bluetooth")] {
                cc.page = page;
                let (w, h, px) = crate::flyout::snapshot(&mut cc, 1.25);
                let path = format!(r"{}\target\cc_{name}{sfx}.png", env!("CARGO_MANIFEST_DIR"));
                assert!(crate::gfx::save_png(&path, w, h, &px));
            }
        }
        crate::i18n::set("en");
    }
}
