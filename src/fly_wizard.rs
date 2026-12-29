//! Assistente de Configuração inicial (Onboarding) do Golden Glass.
//!
//! Abre automaticamente na primeira execução (`SetupDone: false`) ou com `--setup`.
//! Inclui todas as configurações essenciais (Sistema, Aparência + 4 wallpapers GoldenGate 27,
//! Dock, Atalhos com Finder nativo padrão em Win+E e Multi-monitor/OTA), sem dependências
//! externas legadas (Arke / PowerToys).

use crate::config::{self, Config};
use crate::fly_settings::Key;
use crate::flyout::{white, Cmd, Content, Ui, ACCENT};
use crate::i18n::{t, LANGUAGES};
use crate::traffic_lights::{self, TrafficConfig};
use crate::{push, shell, tahoe_pack, Ev};

const WIDTH: f32 = 580.0;
const STEPS: usize = 5;

// Spot IDs
const ID_CLOSE: u32 = 1;
const ID_BACK: u32 = 2;
const ID_NEXT: u32 = 3;
const ID_SKIP: u32 = 4;

// Step 0: System
const ID_LANG_PREV: u32 = 10;
const ID_LANG_NEXT: u32 = 11;
const ID_HIDE_TASKBAR: u32 = 12;
const ID_AUTOSTART: u32 = 13;
const ID_MENUBAR: u32 = 14;

// Step 1: Appearance & Wallpapers
const ID_APPEARANCE_BASE: u32 = 20; // 20..23: auto, light, dark
const ID_WALLPAPER_BASE: u32 = 30;  // 30..34: 4 GoldenGate 27 wallpapers
const ID_LIVE_GLASS: u32 = 38;

// Step 2: Dock
const ID_DOCK_POS_BASE: u32 = 40; // 40..43: left, bottom, right
const ID_ICON_MINUS: u32 = 44;
const ID_ICON_PLUS: u32 = 45;
const ID_MAGNIFY: u32 = 46;
const ID_AUTO_HIDE: u32 = 47;
const ID_RECENTS: u32 = 48;

// Step 3: Shortcuts & Search
const ID_WIN_SPOTLIGHT: u32 = 50;
const ID_ALT_SPACE: u32 = 51;
const ID_SWITCHER: u32 = 52;
const ID_ALT_BACKTICK: u32 = 53;

// Step 4: Monitors & OTA
const ID_SECONDARY_DOCKS: u32 = 60;
const ID_MENUBAR_ALL: u32 = 61;
const ID_WIDGETS: u32 = 62;
const ID_UPDATE_CHECK: u32 = 63;

pub struct SetupWizard {
    step: usize,
    // Config snapshot mirrored locally for immediate visual feedback
    lang_idx: usize,
    hide_taskbar: bool,
    autostart: bool,
    menu_bar: bool,
    appearance_idx: usize,
    selected_wallpaper: Option<usize>,
    wallpaper_msg: Option<String>,
    live_glass: bool,
    dock_pos_idx: usize,
    icon_size: f64,
    magnify: bool,
    auto_hide: bool,
    show_recents: bool,
    win_spotlight: bool,
    spotlight_hotkey: bool,
    app_switcher: bool,
    alt_backtick: bool,
    secondary_docks: bool,
    menu_bar_all_monitors: bool,
    widgets: bool,
    update_check: bool,
}

impl SetupWizard {
    pub fn new(c: &Config) -> Self {
        let lang_idx = LANGUAGES.iter().position(|&(code, _)| code == c.language).unwrap_or(0);
        let appearance_idx = config::APPEARANCES.iter().position(|&a| a == c.appearance).unwrap_or(0);
        let dock_pos_idx = config::POSITIONS.iter().position(|&p| p == c.dock_position).unwrap_or(1);
        Self {
            step: 0,
            lang_idx,
            hide_taskbar: c.hide_taskbar,
            autostart: shell::autostart_enabled(),
            menu_bar: c.menu_bar,
            appearance_idx,
            selected_wallpaper: None,
            wallpaper_msg: None,
            live_glass: c.live_glass,
            dock_pos_idx,
            icon_size: c.icon_size.clamp(32.0, 96.0),
            magnify: c.magnify > 1.05,
            auto_hide: c.auto_hide,
            show_recents: c.show_recents,
            win_spotlight: c.win_spotlight,
            spotlight_hotkey: c.spotlight_hotkey,
            app_switcher: c.app_switcher,
            alt_backtick: c.alt_backtick,
            secondary_docks: c.secondary_docks,
            menu_bar_all_monitors: c.menu_bar_all_monitors,
            widgets: c.desktop_widgets,
            update_check: c.update_check,
        }
    }

    fn is_dark(&self) -> bool {
        match self.appearance_idx {
            1 => false,
            2 => true,
            _ => crate::sysctl::dark(),
        }
    }

    fn emit(&self, k: Key, v: f64) {
        push(Ev::Settings(crate::fly_settings::Change::Set(k, v, true)));
    }

    fn emit_bool(&self, k: Key, v: bool) {
        self.emit(k, if v { 1.0 } else { 0.0 });
    }

    fn fg(&self, dark: bool, a: u8) -> (u8, u8, u8, u8) {
        if dark { (255, 255, 255, a) } else { (22, 24, 30, a) }
    }

    fn fg_muted(&self, dark: bool, a: u8) -> (u8, u8, u8, u8) {
        if dark { (175, 180, 192, a) } else { (95, 100, 112, a) }
    }

    fn card(&self, ui: &mut Ui, dark: bool, x: f32, y: f32, w: f32, h: f32) {
        let bg = if dark { white(0x14) } else { (255, 255, 255, 0xB8) };
        let bdr = if dark { white(0x22) } else { (0, 0, 0, 0x16) };
        ui.fill(x, y, w, h, 12.0, bg);
        ui.outline(x, y, w, h, 12.0, 1.0, bdr);
    }

    fn toggle_card(&self, ui: &mut Ui, dark: bool, id: u32, x: f32, y: f32, w: f32, title: &str, desc: &str, on: bool) -> f32 {
        let h = 54.0;
        self.card(ui, dark, x, y, w, h);
        ui.text(x + 14.0, y + 9.0, title, 13.0, 600, self.fg(dark, 0xF2), w - 76.0);
        ui.text(x + 14.0, y + 29.0, desc, 11.0, 400, self.fg_muted(dark, 0xC8), w - 76.0);
        ui.switch(id, x + w - 50.0, y + (h - 20.0) / 2.0, on);
        h
    }

    fn button(&self, ui: &mut Ui, dark: bool, id: u32, x: f32, y: f32, w: f32, h: f32, label: &str, primary: bool) {
        let hov = ui.hit(id, x, y, w, h);
        let fill = if primary {
            if hov { (ACCENT.0.saturating_add(14), ACCENT.1.saturating_add(14), ACCENT.2, 255) } else { (ACCENT.0, ACCENT.1, ACCENT.2, 255) }
        } else if dark {
            white(if hov { 0x30 } else { 0x20 })
        } else {
            (0, 0, 0, if hov { 0x18 } else { 0x0E })
        };
        ui.fill(x, y, w, h, h / 2.0, fill);
        if !primary {
            ui.outline(x, y, w, h, h / 2.0, 1.0, if dark { white(0x2A) } else { (0, 0, 0, 0x14) });
        }
        let tw = ui.text_w(label, 12.5, 600);
        let txt_col = if primary { white(0xFF) } else { self.fg(dark, 0xF0) };
        ui.text_mid(x + (w - tw) / 2.0, y + h / 2.0, label, 12.5, 600, txt_col, w - 12.0);
    }

    fn segmented(&self, ui: &mut Ui, dark: bool, base_id: u32, x: f32, y: f32, w: f32, labels: &[&str], active_idx: usize) -> f32 {
        let h = 30.0;
        let bg = if dark { white(0x14) } else { (0, 0, 0, 0x0C) };
        ui.fill(x, y, w, h, 8.0, bg);
        let n = labels.len().max(1) as f32;
        let sw = (w - 4.0) / n;
        for (i, label) in labels.iter().enumerate() {
            let sx = x + 2.0 + i as f32 * sw;
            let hov = ui.hit(base_id + i as u32, sx, y + 2.0, sw, h - 4.0);
            if i == active_idx {
                ui.fill(sx, y + 2.0, sw, h - 4.0, 6.5, (ACCENT.0, ACCENT.1, ACCENT.2, 240));
            } else if hov {
                ui.fill(sx, y + 2.0, sw, h - 4.0, 6.5, if dark { white(0x14) } else { (0, 0, 0, 0x0A) });
            }
            let tw = ui.text_w(label, 11.5, 600);
            let col = if i == active_idx { white(0xFF) } else { self.fg(dark, 0xE6) };
            ui.text_mid(sx + (sw - tw) / 2.0, y + h / 2.0, label, 11.5, 600, col, sw - 6.0);
        }
        h
    }
}

impl Content for SetupWizard {
    fn width(&self) -> f32 {
        WIDTH
    }

    fn padding(&self) -> (f32, f32) {
        (22.0, 18.0)
    }

    fn drag_area(&self, _x: f32, y: f32) -> bool {
        y < 36.0
    }

    fn redraw_on_move(&self) -> bool {
        true
    }

    fn draw(&mut self, ui: &mut Ui) -> f32 {
        let dark = self.is_dark();
        let w = WIDTH - 2.0 * crate::flyout::MARGIN - 44.0;
        let mut y = 0.0;

        // Shared macOS GoldenGate 27 traffic lights (close active; min/zoom inactive gray)
        let tl_cfg = TrafficConfig {
            x0: 8.0,
            cy: 8.0,
            radius: 6.0,
            step: 20.0,
            ids: [ID_CLOSE, 0, 0],
            active: [true, false, false],
            dark,
            bgra: false,
        };
        traffic_lights::draw_ui(ui, &tl_cfg);

        let tag = format!("Passo {} de {}", self.step + 1, STEPS);
        let tw = ui.text_w(&tag, 11.5, 500);
        ui.text_mid(w - tw, 8.0, &tag, 11.5, 500, self.fg_muted(dark, 0xC8), tw + 4.0);
        y += 28.0;

        match self.step {
            // Passo 1: Boas-vindas & Sistema
            0 => {
                ui.text(0.0, y, "Bem-vindo ao Golden Glass", 20.0, 700, self.fg(dark, 0xFF), w);
                y += 28.0;
                y += ui.text_wrap(
                    0.0, y,
                    "Configure seu visual macOS GoldenGate 27, papel de parede, Dock e atalhos em poucos passos.",
                    12.0, 400, self.fg_muted(dark, 0xD8), w,
                );
                y += 14.0;

                // Idioma
                let lh = 48.0;
                self.card(ui, dark, 0.0, y, w, lh);
                ui.text_mid(14.0, y + lh / 2.0, "Idioma da interface", 13.0, 600, self.fg(dark, 0xF2), 200.0);
                let lang_name = t(LANGUAGES[self.lang_idx].1);
                let pw = 168.0;
                let px = w - pw - 12.0;
                let py = y + (lh - 26.0) / 2.0;
                ui.fill(px, py, pw, 26.0, 7.0, if dark { white(0x18) } else { (0, 0, 0, 0x0A) });
                let prev_hov = ui.hit(ID_LANG_PREV, px, py, 28.0, 26.0);
                let next_hov = ui.hit(ID_LANG_NEXT, px + pw - 28.0, py, 28.0, 26.0);
                ui.text_mid(px + 9.0, py + 13.0, "‹", 15.0, 600, self.fg(dark, if prev_hov { 0xFF } else { 0xB8 }), 16.0);
                ui.text_mid(px + pw - 17.0, py + 13.0, "›", 15.0, 600, self.fg(dark, if next_hov { 0xFF } else { 0xB8 }), 16.0);
                let lw = ui.text_w(lang_name, 11.5, 600);
                ui.text_mid(px + (pw - lw) / 2.0, py + 13.0, lang_name, 11.5, 600, self.fg(dark, 0xF5), pw - 56.0);
                y += lh + 10.0;

                y += self.toggle_card(
                    ui, dark, ID_HIDE_TASKBAR, 0.0, y, w,
                    "Ocultar a barra de tarefas do Windows",
                    "Substitui a barra nativa pela Dock e barra de menus Golden Glass.",
                    self.hide_taskbar,
                ) + 9.0;
                y += self.toggle_card(
                    ui, dark, ID_AUTOSTART, 0.0, y, w,
                    "Iniciar automaticamente com o Windows",
                    "Mantém o Golden Glass ativo assim que você entra no sistema.",
                    self.autostart,
                ) + 9.0;
                y += self.toggle_card(
                    ui, dark, ID_MENUBAR, 0.0, y, w,
                    "Mostrar barra de menus superior",
                    "Exibe os menus do app ativo, Central de Controle, Wi-Fi e relógio.",
                    self.menu_bar,
                ) + 8.0;
            }
            // Passo 2: Aparência & Wallpapers GoldenGate 27
            1 => {
                ui.text(0.0, y, "Aparência e Papel de Parede", 20.0, 700, self.fg(dark, 0xFF), w);
                y += 28.0;
                ui.text(0.0, y, "Escolha o tema e um dos 4 wallpapers exclusivos GoldenGate 27.", 12.0, 400, self.fg_muted(dark, 0xD8), w);
                y += 22.0;

                y += self.segmented(ui, dark, ID_APPEARANCE_BASE, 0.0, y, w, &["Automático", "Claro", "Escuro"], self.appearance_idx) + 12.0;

                // 2x2 GoldenGate 27 wallpapers grid
                let gap = 10.0;
                let tw = (w - gap) / 2.0;
                let th = 78.0;
                for (i, &(_, label, is_dark, _)) in tahoe_pack::WALLPAPERS.iter().enumerate() {
                    let col = (i % 2) as f32;
                    let row = (i / 2) as f32;
                    let tx = col * (tw + gap);
                    let ty = y + row * (th + 22.0);
                    let hov = ui.hit(ID_WALLPAPER_BASE + i as u32, tx, ty, tw, th + 16.0);
                    let selected = self.selected_wallpaper == Some(i);
                    let bg = if dark { (0x26, 0x27, 0x2E, 0xF5) } else { (0xEE, 0xF0, 0xF5, 0xFF) };
                    ui.fill(tx, ty, tw, th, 9.0, bg);
                    if let Some(img) = tahoe_pack::wallpaper_thumb(i) {
                        ui.image(&img, tx + 2.0, ty + 2.0, tw - 4.0, th - 4.0);
                    }
                    let bdr = if selected || hov {
                        (ACCENT.0, ACCENT.1, ACCENT.2, 255)
                    } else if dark {
                        white(0x2A)
                    } else {
                        (0, 0, 0, 0x1A)
                    };
                    ui.outline(tx, ty, tw, th, 9.0, if selected { 2.4 } else if hov { 1.8 } else { 1.0 }, bdr);
                    let mode_lbl = if is_dark { t("Dark") } else { t("Light") };
                    let suffix = if selected { " ✓" } else { "" };
                    ui.text(tx + 2.0, ty + th + 3.0, &format!("{} · {mode_lbl}{suffix}", t(label)), 10.5, 500, self.fg(dark, 0xE8), tw - 4.0);
                }
                y += 2.0 * (th + 22.0) + 6.0;

                y += self.toggle_card(
                    ui, dark, ID_LIVE_GLASS, 0.0, y, w,
                    "Vidro translúcido ao vivo",
                    "Mostra janelas e papel de parede desfocados através do Liquid Glass.",
                    self.live_glass,
                ) + 6.0;

                if let Some(ref msg) = self.wallpaper_msg {
                    ui.text(2.0, y, msg, 11.0, 500, (0x30, 0xD1, 0x58, 0xFF), w);
                    y += 14.0;
                }
            }
            // Passo 3: Dock
            2 => {
                ui.text(0.0, y, "Dock", 20.0, 700, self.fg(dark, 0xFF), w);
                y += 28.0;
                ui.text(0.0, y, "Ajuste a posição, o tamanho e o comportamento da sua Dock.", 12.0, 400, self.fg_muted(dark, 0xD8), w);
                y += 22.0;

                ui.text(2.0, y, "POSIÇÃO NA TELA", 10.0, 600, self.fg_muted(dark, 0xB8), w);
                y += 16.0;
                y += self.segmented(ui, dark, ID_DOCK_POS_BASE, 0.0, y, w, &["Esquerda", "Embaixo", "Direita"], self.dock_pos_idx) + 12.0;

                // Icon size stepper card
                let sh = 50.0;
                self.card(ui, dark, 0.0, y, w, sh);
                ui.text_mid(14.0, y + sh / 2.0, "Tamanho dos ícones", 13.0, 600, self.fg(dark, 0xF2), 200.0);
                let sz_txt = format!("{:.0} px", self.icon_size);
                self.button(ui, dark, ID_ICON_MINUS, w - 134.0, y + 12.0, 32.0, 26.0, "−", false);
                let sw = ui.text_w(&sz_txt, 12.5, 600);
                ui.text_mid(w - 94.0 + (48.0 - sw) / 2.0, y + sh / 2.0, &sz_txt, 12.5, 600, self.fg(dark, 0xF5), 52.0);
                self.button(ui, dark, ID_ICON_PLUS, w - 44.0, y + 12.0, 32.0, 26.0, "+", false);
                y += sh + 9.0;

                y += self.toggle_card(
                    ui, dark, ID_MAGNIFY, 0.0, y, w,
                    "Ampliação ao passar o mouse",
                    "Aumenta suavemente os ícones quando o cursor passa pela Dock.",
                    self.magnify,
                ) + 9.0;
                y += self.toggle_card(
                    ui, dark, ID_AUTO_HIDE, 0.0, y, w,
                    "Ocultar a Dock automaticamente",
                    "Recolhe a Dock quando não estiver em uso para ganhar espaço na tela.",
                    self.auto_hide,
                ) + 9.0;
                y += self.toggle_card(
                    ui, dark, ID_RECENTS, 0.0, y, w,
                    "Mostrar apps recentes",
                    "Mantém uma área com os últimos aplicativos abertos na Dock.",
                    self.show_recents,
                ) + 8.0;
            }
            // Passo 4: Atalhos & Busca
            3 => {
                ui.text(0.0, y, "Atalhos e Busca", 20.0, 700, self.fg(dark, 0xFF), w);
                y += 28.0;
                ui.text(0.0, y, "Atalhos rápidos para deixar a navegação igual à do macOS.", 12.0, 400, self.fg_muted(dark, 0xD8), w);
                y += 20.0;

                // Info card: Win+E Finder native
                let fh = 50.0;
                self.card(ui, dark, 0.0, y, w, fh);
                ui.text(14.0, y + 8.0, "Win + E abre o Finder nativo", 13.0, 600, self.fg(dark, 0xF2), w - 120.0);
                ui.text(14.0, y + 27.0, "Integrado por padrão — substitui o Explorer sem instalar apps extras.", 11.0, 400, self.fg_muted(dark, 0xC8), w - 120.0);
                let blbl = "Ativo";
                let bw = ui.text_w(blbl, 10.5, 600) + 16.0;
                ui.fill(w - bw - 14.0, y + 15.0, bw, 20.0, 10.0, (0x30, 0xD1, 0x58, 0x3A));
                ui.text_mid(w - bw - 6.0, y + 25.0, blbl, 10.5, 600, (0x30, 0xD1, 0x58, 0xFF), bw);
                y += fh + 9.0;

                y += self.toggle_card(
                    ui, dark, ID_WIN_SPOTLIGHT, 0.0, y, w,
                    "Tecla Windows abre o painel Applications",
                    "Um toque simples na tecla Windows abre o lançador Golden Glass.",
                    self.win_spotlight,
                ) + 9.0;
                y += self.toggle_card(
                    ui, dark, ID_ALT_SPACE, 0.0, y, w,
                    "Alt + Espaço abre o Spotlight",
                    "Busca instantânea de apps, arquivos, cálculos e moedas.",
                    self.spotlight_hotkey,
                ) + 9.0;
                y += self.toggle_card(
                    ui, dark, ID_SWITCHER, 0.0, y, w,
                    "Alt + Tab no estilo Mac",
                    "Alterna entre janelas com barra translúcida no centro da tela.",
                    self.app_switcher,
                ) + 9.0;
                y += self.toggle_card(
                    ui, dark, ID_ALT_BACKTICK, 0.0, y, w,
                    "Alt + ' alterna janelas do mesmo app",
                    "Troca rapidamente entre múltiplas janelas abertas do aplicativo atual.",
                    self.alt_backtick,
                ) + 8.0;
            }
            // Passo 5: Tudo pronto
            _ => {
                ui.text(0.0, y, "Tudo pronto", 20.0, 700, self.fg(dark, 0xFF), w);
                y += 28.0;
                ui.text(0.0, y, "Finalize as opções de monitores e atualizações. Você pode mudar tudo depois em Configurações.", 12.0, 400, self.fg_muted(dark, 0xD8), w);
                y += 22.0;

                y += self.toggle_card(
                    ui, dark, ID_SECONDARY_DOCKS, 0.0, y, w,
                    "Dock em todos os monitores",
                    "Exibe uma Dock na tela de cada monitor conectado.",
                    self.secondary_docks,
                ) + 9.0;
                y += self.toggle_card(
                    ui, dark, ID_MENUBAR_ALL, 0.0, y, w,
                    "Barra de menus em todos os monitores",
                    "Mantém a barra superior visível em telas secundárias.",
                    self.menu_bar_all_monitors,
                ) + 9.0;
                y += self.toggle_card(
                    ui, dark, ID_WIDGETS, 0.0, y, w,
                    "Widgets na área de trabalho",
                    "Ativa os widgets estilo macOS (relógio, clima, bateria e mais).",
                    self.widgets,
                ) + 9.0;
                y += self.toggle_card(
                    ui, dark, ID_UPDATE_CHECK, 0.0, y, w,
                    "Atualizações automáticas (OTA)",
                    "Verifica novas versões do Golden Glass no GitHub em segundo plano.",
                    self.update_check,
                ) + 12.0;

                self.card(ui, dark, 0.0, y, w, 46.0);
                ui.text_mid(14.0, y + 15.0, "✓ Finder nativo padrão (Win + E) · sem apps externos obrigatórios", 11.5, 600, (0x30, 0xD1, 0x58, 0xFF), w - 28.0);
                let wp_info = match self.selected_wallpaper {
                    Some(idx) => format!("✓ Papel de parede: {}", t(tahoe_pack::WALLPAPERS[idx].1)),
                    None => "• Papel de parede atual do Windows mantido".into(),
                };
                ui.text_mid(14.0, y + 32.0, &wp_info, 11.0, 400, self.fg_muted(dark, 0xD8), w - 28.0);
                y += 52.0;
            }
        }

        if y < 340.0 {
            y = 340.0;
        }
        ui.divider(y + 8.0);
        y += 22.0;

        // Footer: progress dots + Back / Skip / Next
        let dot_cy = y + 14.0;
        for i in 0..STEPS {
            let cx = 6.0 + i as f32 * 14.0;
            let col = if i == self.step { (ACCENT.0, ACCENT.1, ACCENT.2, 255) } else if dark { white(0x40) } else { (0, 0, 0, 0x26) };
            ui.circle(cx, dot_cy, if i == self.step { 4.0 } else { 3.0 }, col);
        }

        let next_lbl = if self.step + 1 == STEPS { "Começar" } else { "Continuar" };
        self.button(ui, dark, ID_NEXT, w - 106.0, y, 106.0, 28.0, next_lbl, true);
        if self.step > 0 {
            self.button(ui, dark, ID_BACK, w - 200.0, y, 86.0, 28.0, "Voltar", false);
        } else {
            self.button(ui, dark, ID_SKIP, w - 200.0, y, 86.0, 28.0, "Pular", false);
        }
        y + 32.0
    }

    fn click(&mut self, id: u32, _fx: f32) -> Cmd {
        match id {
            ID_CLOSE | ID_SKIP => {
                push(Ev::FinishSetup);
                Cmd::Close
            }
            ID_BACK => {
                if self.step > 0 {
                    self.step -= 1;
                }
                Cmd::None
            }
            ID_NEXT => {
                if self.step + 1 < STEPS {
                    self.step += 1;
                    Cmd::None
                } else {
                    push(Ev::FinishSetup);
                    Cmd::Close
                }
            }
            ID_LANG_PREV => {
                self.lang_idx = if self.lang_idx == 0 { LANGUAGES.len() - 1 } else { self.lang_idx - 1 };
                self.emit(Key::Language, self.lang_idx as f64);
                Cmd::None
            }
            ID_LANG_NEXT => {
                self.lang_idx = (self.lang_idx + 1) % LANGUAGES.len();
                self.emit(Key::Language, self.lang_idx as f64);
                Cmd::None
            }
            ID_HIDE_TASKBAR => {
                self.hide_taskbar = !self.hide_taskbar;
                self.emit_bool(Key::HideTaskbar, self.hide_taskbar);
                Cmd::None
            }
            ID_AUTOSTART => {
                self.autostart = !self.autostart;
                shell::set_autostart(self.autostart);
                Cmd::None
            }
            ID_MENUBAR => {
                self.menu_bar = !self.menu_bar;
                self.emit_bool(Key::MenuBar, self.menu_bar);
                Cmd::None
            }
            id if (ID_APPEARANCE_BASE..ID_APPEARANCE_BASE + 3).contains(&id) => {
                self.appearance_idx = (id - ID_APPEARANCE_BASE) as usize;
                self.emit(Key::Appearance, self.appearance_idx as f64);
                Cmd::None
            }
            id if (ID_WALLPAPER_BASE..ID_WALLPAPER_BASE + 4).contains(&id) => {
                let idx = (id - ID_WALLPAPER_BASE) as usize;
                if tahoe_pack::apply_wallpaper(idx) {
                    self.selected_wallpaper = Some(idx);
                    self.wallpaper_msg = Some(format!("Aplicado: {} ✓", t(tahoe_pack::WALLPAPERS[idx].1)));
                }
                Cmd::None
            }
            ID_LIVE_GLASS => {
                self.live_glass = !self.live_glass;
                self.emit_bool(Key::LiveGlass, self.live_glass);
                Cmd::None
            }
            id if (ID_DOCK_POS_BASE..ID_DOCK_POS_BASE + 3).contains(&id) => {
                self.dock_pos_idx = (id - ID_DOCK_POS_BASE) as usize;
                self.emit(Key::DockPosition, self.dock_pos_idx as f64);
                Cmd::None
            }
            ID_ICON_MINUS => {
                self.icon_size = (self.icon_size - 4.0).clamp(32.0, 96.0);
                self.emit(Key::IconSize, self.icon_size);
                Cmd::None
            }
            ID_ICON_PLUS => {
                self.icon_size = (self.icon_size + 4.0).clamp(32.0, 96.0);
                self.emit(Key::IconSize, self.icon_size);
                Cmd::None
            }
            ID_MAGNIFY => {
                self.magnify = !self.magnify;
                self.emit(Key::Magnify, if self.magnify { 1.45 } else { 1.0 });
                Cmd::None
            }
            ID_AUTO_HIDE => {
                self.auto_hide = !self.auto_hide;
                self.emit_bool(Key::AutoHide, self.auto_hide);
                Cmd::None
            }
            ID_RECENTS => {
                self.show_recents = !self.show_recents;
                self.emit_bool(Key::Recents, self.show_recents);
                Cmd::None
            }
            ID_WIN_SPOTLIGHT => {
                self.win_spotlight = !self.win_spotlight;
                self.emit_bool(Key::WinSpotlight, self.win_spotlight);
                Cmd::None
            }
            ID_ALT_SPACE => {
                self.spotlight_hotkey = !self.spotlight_hotkey;
                self.emit_bool(Key::SpotlightHotkey, self.spotlight_hotkey);
                Cmd::None
            }
            ID_SWITCHER => {
                self.app_switcher = !self.app_switcher;
                self.emit_bool(Key::Switcher, self.app_switcher);
                Cmd::None
            }
            ID_ALT_BACKTICK => {
                self.alt_backtick = !self.alt_backtick;
                self.emit_bool(Key::AltBacktick, self.alt_backtick);
                Cmd::None
            }
            ID_SECONDARY_DOCKS => {
                self.secondary_docks = !self.secondary_docks;
                self.emit_bool(Key::SecondaryDocks, self.secondary_docks);
                Cmd::None
            }
            ID_MENUBAR_ALL => {
                self.menu_bar_all_monitors = !self.menu_bar_all_monitors;
                self.emit_bool(Key::MenuBarAllMonitors, self.menu_bar_all_monitors);
                Cmd::None
            }
            ID_WIDGETS => {
                self.widgets = !self.widgets;
                self.emit_bool(Key::Widgets, self.widgets);
                Cmd::None
            }
            ID_UPDATE_CHECK => {
                self.update_check = !self.update_check;
                push(Ev::SetUpdateCheck(self.update_check));
                Cmd::None
            }
            _ => Cmd::None,
        }
    }

    fn key(&mut self, vk: u32) -> Cmd {
        if vk == 0x1B {
            push(Ev::FinishSetup);
            return Cmd::Close;
        }
        Cmd::None
    }
}
