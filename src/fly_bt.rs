//! The Bluetooth extra: radio switch, paired devices (with connection state & battery),
//! and available nearby Bluetooth devices discovered by Windows.
//! Every WinRT call runs on a worker thread that posts WM_FLY_DATA when ready.

use std::sync::{Arc, Mutex};
use std::time::Instant;

use windows::Devices::Radios::RadioState;

use crate::fly_wifi::spawn;
use crate::flyout::{ink, white, Cmd, Content, Ui, ACCENT4};
use crate::sysctl::{self, BtDevice};

const ID_SWITCH: u32 = 1;
const ID_REFRESH: u32 = 2;
const ID_SETTINGS: u32 = 3;
const ID_PAIRED: u32 = 100;
const ID_AVAIL: u32 = 200;
const ROW_H: f32 = 38.0;
const MAX_PAIRED: usize = 12;
const MAX_AVAIL: usize = 12;

#[derive(Default)]
struct State {
    loaded: bool,
    on: Option<bool>,
    scanning: bool,
    paired: Vec<BtDevice>,
    available: Vec<BtDevice>,
}

pub struct BluetoothFly {
    hwnd: isize,
    st: Arc<Mutex<State>>,
    born: Instant,
}

impl BluetoothFly {
    pub fn new() -> BluetoothFly {
        BluetoothFly {
            hwnd: 0,
            st: Arc::new(Mutex::new(State::default())),
            born: Instant::now(),
        }
    }

    fn reload(&self, include_available: bool) {
        let st = self.st.clone();
        {
            let mut s = st.lock().unwrap();
            if s.scanning {
                return;
            }
            s.scanning = true;
        }
        spawn(self.hwnd, move || {
            let on = sysctl::bluetooth()
                .map(|r| r.State().is_ok_and(|x| x == RadioState::On));
            let (paired, available) = if on == Some(true) {
                let p = sysctl::bt_paired();
                let a = if include_available {
                    sysctl::bt_available(&p)
                } else {
                    st.lock().unwrap().available.iter().map(|d| BtDevice { name: d.name.clone(), connected: d.connected }).collect()
                };
                (p, a)
            } else {
                (Vec::new(), Vec::new())
            };
            let mut s = st.lock().unwrap();
            s.loaded = true;
            s.on = on;
            s.paired = paired;
            s.available = available;
            s.scanning = false;
        });
    }
}

impl Content for BluetoothFly {
    fn width(&self) -> f32 {
        326.0
    }

    fn period_ms(&self) -> u32 {
        4000
    }

    fn animating(&self) -> bool {
        self.st.lock().unwrap().scanning
    }

    fn opened(&mut self, hwnd: isize) {
        self.hwnd = hwnd;
        self.reload(true);
    }

    fn tick(&mut self) {
        self.reload(true);
    }

    fn click(&mut self, id: u32, _fx: f32) -> Cmd {
        match id {
            ID_SWITCH => {
                let on = {
                    let mut s = self.st.lock().unwrap();
                    let Some(cur) = s.on else { return Cmd::None };
                    let next = !cur;
                    s.on = Some(next);
                    if !next {
                        s.paired.clear();
                        s.available.clear();
                    }
                    s.scanning = true;
                    next
                };
                let st = self.st.clone();
                spawn(self.hwnd, move || {
                    if let Some(r) = sysctl::bluetooth() {
                        sysctl::set_radio(&r, on);
                    }
                    if on {
                        // paired devices reconnect a moment after the radio comes up
                        std::thread::sleep(std::time::Duration::from_millis(1200));
                        let p = sysctl::bt_paired();
                        let a = sysctl::bt_available(&p);
                        let mut s = st.lock().unwrap();
                        s.paired = p;
                        s.available = a;
                    }
                    let mut s = st.lock().unwrap();
                    s.on = sysctl::bluetooth().map(|r| r.State().is_ok_and(|x| x == RadioState::On));
                    s.loaded = true;
                    s.scanning = false;
                });
                Cmd::None
            }
            ID_REFRESH => {
                self.reload(true);
                Cmd::None
            }
            ID_SETTINGS => Cmd::Launch("ms-settings:bluetooth".into()),
            id if (ID_PAIRED..ID_PAIRED + MAX_PAIRED as u32).contains(&id) => {
                Cmd::Launch("ms-settings:bluetooth".into())
            }
            id if (ID_AVAIL..ID_AVAIL + MAX_AVAIL as u32).contains(&id) => {
                Cmd::Launch("ms-settings:bluetooth".into())
            }
            _ => Cmd::None,
        }
    }

    fn draw(&mut self, ui: &mut Ui) -> f32 {
        let w = ui.w;
        let st = self.st.lock().unwrap();

        // header
        ui.text_mid(8.0, 10.0, crate::i18n::t("Bluetooth"), 13.5, 600, ink(0xF2), 0.0);
        if let Some(on) = st.on {
            ui.switch(ID_SWITCH, w - 4.0 - 36.0, 0.0, on);
        }
        if st.on == Some(true) {
            let (cx, cy, r) = (w - 4.0 - 36.0 - 8.0 - 12.0, 10.0, 12.0);
            if st.scanning {
                spinner(ui, cx, cy, self.born.elapsed().as_secs_f32());
            } else {
                if ui.hit(ID_REFRESH, cx - r, cy - r, 2.0 * r, 2.0 * r) {
                    ui.circle(cx, cy, r, ink(0x16));
                }
                ui.glyph(cx, cy, '\u{E72C}', 12.0, ink(0xC8));
            }
        }

        let mut y = 28.0;
        if !st.loaded {
            y += ui.text_wrap(8.0, y, crate::i18n::t("Loading…"), 11.5, 400, ink(0xB8), w - 16.0) + 4.0;
        } else {
            match st.on {
                None => {
                    y += ui.text_wrap(8.0, y, crate::i18n::t("No Bluetooth adapter found."), 11.5, 400, ink(0xB8), w - 16.0) + 4.0;
                }
                Some(false) => {
                    y += ui.text_wrap(8.0, y, crate::i18n::t("Bluetooth is off."), 11.5, 400, ink(0xB8), w - 16.0) + 4.0;
                }
                Some(true) => {
                    // paired devices
                    ui.text(8.0, y, crate::i18n::t("My Devices"), 11.5, 600, ink(0xB8), 0.0);
                    y += ui.line_h(11.5, 600) + 2.0;
                    let batt = crate::wireless::devices().0;
                    if st.paired.is_empty() {
                        y += ui.text_wrap(
                            8.0,
                            y,
                            if st.scanning {
                                crate::i18n::t("Looking for devices…")
                            } else {
                                crate::i18n::t("No paired devices")
                            },
                            11.5,
                            400,
                            ink(0x98),
                            w - 16.0,
                        ) + 4.0;
                    } else {
                        for (i, d) in st.paired.iter().take(MAX_PAIRED).enumerate() {
                            let mut sub = crate::i18n::t(if d.connected { "Connected" } else { "Not Connected" }).to_string();
                            let nl = d.name.to_lowercase();
                            if let Some(b) = batt.iter().find(|b| b.known && {
                                let bn = b.name.to_lowercase();
                                bn.contains(&nl) || nl.contains(&bn)
                            }) {
                                sub = format!("{sub} · {}%", b.level);
                            }
                            ui.row(ID_PAIRED + i as u32, 0.0, y, w, ROW_H);
                            bt_row(ui, y, w, &d.name, Some(&sub), d.connected);
                            y += ROW_H;
                        }
                    }

                    // available nearby devices
                    y += 6.0;
                    ui.text(8.0, y, "Dispositivos Disponíveis", 11.5, 600, ink(0xB8), 0.0);
                    y += ui.line_h(11.5, 600) + 2.0;
                    if st.available.is_empty() {
                        y += ui.text_wrap(
                            8.0,
                            y,
                            if st.scanning {
                                crate::i18n::t("Looking for devices…")
                            } else {
                                "Nenhum dispositivo disponível encontrado."
                            },
                            11.5,
                            400,
                            ink(0x98),
                            w - 16.0,
                        ) + 4.0;
                    } else {
                        for (i, d) in st.available.iter().take(MAX_AVAIL).enumerate() {
                            ui.row(ID_AVAIL + i as u32, 0.0, y, w, ROW_H);
                            bt_row(ui, y, w, &d.name, Some("Disponível para parear"), false);
                            y += ROW_H;
                        }
                    }
                }
            }
        }

        // footer
        y += 8.0;
        ui.fill(8.0, y, w - 16.0, 1.0, 0.0, ink(0x1A));
        y += 1.0 + 8.0;
        ui.row(ID_SETTINGS, 0.0, y, w, 30.0);
        ui.text_mid(8.0, y + 15.0, crate::i18n::t("Bluetooth Settings…"), 13.0, 400, ink(0xF2), 0.0);
        y + 30.0 - 3.0
    }
}

fn device_glyph(name: &str) -> char {
    let n = name.to_lowercase();
    if ["headphone", "headset", "earbud", "buds", "airpods", "fone", "jbl", "sony wh", "sony wf"]
        .iter()
        .any(|k| n.contains(k))
    {
        '\u{E7F6}'
    } else if n.contains("mouse") || n.contains("mx ") {
        '\u{E962}'
    } else if n.contains("keyboard") || n.contains("keys") || n.contains("teclado") {
        '\u{E765}'
    } else if n.contains("controller") || n.contains("gamepad") || n.contains("xbox") || n.contains("dualsense") {
        '\u{E7FC}'
    } else if n.contains("speaker") || n.contains("caixa") || n.contains("soundbar") {
        '\u{E7F5}'
    } else {
        '\u{E702}'
    }
}

fn bt_row(ui: &mut Ui, y: f32, w: f32, name: &str, sub: Option<&str>, active: bool) {
    let (cx, cy) = (8.0 + 14.0, y + ROW_H / 2.0);
    ui.circle(cx, cy, 13.0, if active { ACCENT4 } else { ink(0x1A) });
    ui.glyph(cx, cy, device_glyph(name), 13.0, if active { white(255) } else { ink(0xD8) });
    let tx = 44.0;
    let max_w = w - tx - 10.0;
    if let Some(sub) = sub {
        ui.text_mid(tx, y + ROW_H / 2.0 - 7.0, name, 13.0, 500, ink(0xF2), max_w);
        ui.text_mid(tx, y + ROW_H / 2.0 + 8.0, sub, 11.0, 400, ink(0x9A), max_w);
    } else {
        ui.text_mid(tx, cy, name, 13.0, 500, ink(0xF2), max_w);
    }
}

/// The macOS activity spinner: eight spokes, the brightest one going round once a second.
fn spinner(ui: &mut Ui, cx: f32, cy: f32, secs: f32) {
    const N: usize = 8;
    let head = (secs * N as f32) as usize % N;
    for i in 0..N {
        let ang = i as f32 * std::f32::consts::TAU / N as f32;
        let age = (head + N - i) % N;
        let a = (220 - age as u32 * 24).max(32) as u8;
        let (dx, dy) = (ang.cos(), ang.sin());
        let (x0, y0) = (cx + dx * 3.8, cy + dy * 3.8);
        let (x1, y1) = (cx + dx * 7.2, cy + dy * 7.2);
        ui.line(x0, y0, x1, y1, 1.6, ink(a));
    }
}
