//! Assistente de Configuração inicial (Onboarding) do TahoeGlass.
//!
//! Abre automaticamente na primeira execução (`SetupDone: false`) ou com `--setup`.
//! Detecta dependências opcionais (Arke como Finder e PowerToys Peek para Quick Look),
//! permite baixar/instalar o Arke com um clique e aplicar as opções principais em pt-BR.

use std::sync::{Arc, Mutex};

use crate::config::Config;
use crate::fly_settings::Key;
use crate::flyout::{white, Cmd, Content, Ui, ACCENT};
use crate::{push, shell, Ev};

const WIDTH: f32 = 560.0;
const STEPS: usize = 4;

// Spot IDs
const ID_CLOSE: u32 = 1;
const ID_BACK: u32 = 2;
const ID_NEXT: u32 = 3;
const ID_SKIP: u32 = 4;
const ID_RECHECK: u32 = 5;

const ID_HIDE_TASKBAR: u32 = 10;
const ID_AUTOSTART: u32 = 11;
const ID_USE_ARKE: u32 = 12;
const ID_INSTALL_ARKE: u32 = 13;
const ID_INSTALL_POWERTOYS: u32 = 14;
const ID_WIN_SPOTLIGHT: u32 = 15;
const ID_ALT_SPACE: u32 = 16;
const ID_SWITCHER: u32 = 17;
const ID_SECONDARY_DOCKS: u32 = 18;
const ID_UPDATE_CHECK: u32 = 19;

const POWERTOYS_URL: &str = "https://github.com/microsoft/PowerToys/releases/latest";

#[derive(Clone, PartialEq, Eq)]
enum DlState {
    Idle,
    Downloading,
    Launched,
    Failed(String),
}

pub struct SetupWizard {
    step: usize,
    hwnd: isize,
    // Config snapshot mirrored locally for immediate visual feedback
    hide_taskbar: bool,
    autostart: bool,
    use_arke: bool,
    win_spotlight: bool,
    spotlight_hotkey: bool,
    app_switcher: bool,
    secondary_docks: bool,
    update_check: bool,
    // Dependency detection
    arke_path: Option<String>,
    powertoys_path: Option<String>,
    arke_dl: Arc<Mutex<DlState>>,
}

impl SetupWizard {
    pub fn new(c: &Config) -> Self {
        Self {
            step: 0,
            hwnd: 0,
            hide_taskbar: c.hide_taskbar,
            autostart: shell::autostart_enabled(),
            use_arke: c.use_arke,
            win_spotlight: c.win_spotlight,
            spotlight_hotkey: c.spotlight_hotkey,
            app_switcher: c.app_switcher,
            secondary_docks: c.secondary_docks,
            update_check: c.update_check,
            arke_path: shell::find_arke(),
            powertoys_path: shell::find_powertoys(),
            arke_dl: Arc::new(Mutex::new(DlState::Idle)),
        }
    }

    fn recheck(&mut self) {
        self.arke_path = shell::find_arke();
        self.powertoys_path = shell::find_powertoys();
    }

    fn emit_bool(&self, k: Key, v: bool) {
        push(Ev::Settings(crate::fly_settings::Change::Set(k, if v { 1.0 } else { 0.0 }, true)));
    }

    fn start_arke_download(&mut self) {
        {
            let mut st = self.arke_dl.lock().unwrap();
            if *st == DlState::Downloading {
                return;
            }
            *st = DlState::Downloading;
        }
        let st = self.arke_dl.clone();
        let hwnd = self.hwnd;
        std::thread::spawn(move || {
            let res = shell::download_and_launch_arke();
            {
                let mut g = st.lock().unwrap();
                *g = match res {
                    Ok(()) => DlState::Launched,
                    Err(e) => DlState::Failed(e),
                };
            }
            if hwnd != 0 {
                unsafe {
                    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
                    use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
                    let _ = PostMessageW(HWND(hwnd as *mut _), crate::flyout::WM_FLY_DATA, WPARAM(0), LPARAM(0));
                }
            }
        });
    }

    fn card(&self, ui: &mut Ui, x: f32, y: f32, w: f32, h: f32) {
        ui.fill(x, y, w, h, 12.0, white(0x14));
        ui.outline(x, y, w, h, 12.0, 1.0, white(0x22));
    }

    fn toggle_card(&self, ui: &mut Ui, id: u32, x: f32, y: f32, w: f32, title: &str, desc: &str, on: bool) -> f32 {
        let h = 58.0;
        self.card(ui, x, y, w, h);
        ui.text(x + 14.0, y + 11.0, title, 13.5, 600, white(0xF2), w - 76.0);
        ui.text(x + 14.0, y + 32.0, desc, 11.5, 400, white(0x9C), w - 76.0);
        ui.switch(id, x + w - 50.0, y + (h - 20.0) / 2.0, on);
        h
    }

    fn button(&self, ui: &mut Ui, id: u32, x: f32, y: f32, w: f32, h: f32, label: &str, primary: bool) {
        ui.hit(id, x, y, w, h);
        let fill = if primary { (ACCENT.0, ACCENT.1, ACCENT.2, 255) } else { white(0x24) };
        ui.fill(x, y, w, h, h / 2.0, fill);
        if !primary {
            ui.outline(x, y, w, h, h / 2.0, 1.0, white(0x30));
        }
        let tw = ui.text_w(label, 12.5, 600);
        ui.text_mid(x + (w - tw) / 2.0, y + h / 2.0, label, 12.5, 600, white(0xFF), w - 12.0);
    }

    fn badge(&self, ui: &mut Ui, x: f32, y: f32, label: &str, ok: bool) -> f32 {
        let tw = ui.text_w(label, 10.5, 600);
        let w = tw + 16.0;
        let bg = if ok { (0x30, 0xD1, 0x58, 0x3A) } else { (0xFF, 0x9F, 0x0A, 0x3A) };
        let fg = if ok { (0x6D, 0xF0, 0x8C, 0xFF) } else { (0xFF, 0xC6, 0x6D, 0xFF) };
        ui.fill(x, y, w, 20.0, 10.0, bg);
        ui.text_mid(x + 8.0, y + 10.0, label, 10.5, 600, fg, w);
        w
    }
}

impl Content for SetupWizard {
    fn width(&self) -> f32 {
        WIDTH
    }

    fn padding(&self) -> (f32, f32) {
        (22.0, 18.0)
    }

    fn opened(&mut self, hwnd: isize) {
        self.hwnd = hwnd;
    }

    fn drag_area(&self, _x: f32, y: f32) -> bool {
        y < 36.0
    }

    fn data(&mut self) {
        self.recheck();
    }

    fn draw(&mut self, ui: &mut Ui) -> f32 {
        let w = WIDTH - 2.0 * crate::flyout::MARGIN - 44.0;
        let mut y = 0.0;

        // Header bar (traffic lights + step label)
        ui.hit(ID_CLOSE, 0.0, 0.0, 16.0, 16.0);
        ui.circle(8.0, 8.0, 6.0, (0xFF, 0x5F, 0x57, 0xFF));
        let tag = format!("Passo {} de {}", self.step + 1, STEPS);
        let tw = ui.text_w(&tag, 11.5, 500);
        ui.text_mid(w - tw, 8.0, &tag, 11.5, 500, white(0x88), tw + 4.0);
        y += 28.0;

        // Step content
        match self.step {
            0 => {
                ui.text(0.0, y, "Bem-vindo ao Golden Glass", 20.0, 700, white(0xFF), w);
                y += 28.0;
                y += ui.text_wrap(0.0, y, "Configure sua barra de menus Liquid Glass e a dock em poucos segundos.", 12.5, 400, white(0xB8), w);
                y += 18.0;

                y += self.toggle_card(
                    ui, ID_HIDE_TASKBAR, 0.0, y, w,
                    "Ocultar a barra de tarefas do Windows",
                    "Substitui a taskbar nativa pela dock e barra superior do Golden Glass.",
                    self.hide_taskbar,
                ) + 10.0;
                y += self.toggle_card(
                    ui, ID_AUTOSTART, 0.0, y, w,
                    "Iniciar automaticamente com o Windows",
                    "Mantém o Golden Glass ativo ao ligar o computador.",
                    self.autostart,
                ) + 10.0;
            }
            1 => {
                ui.text(0.0, y, "Dependências recomendadas", 20.0, 700, white(0xFF), w);
                y += 28.0;
                y += ui.text_wrap(0.0, y, "O assistente detecta o que já está instalado no seu PC e facilita o download do que faltar.", 12.5, 400, white(0xB8), w);
                y += 16.0;

                // Card: Arke
                let dl_state = self.arke_dl.lock().unwrap().clone();
                let ch = 84.0;
                self.card(ui, 0.0, y, w, ch);
                ui.text(14.0, y + 12.0, "Arke (Finder em Rust)", 14.0, 600, white(0xFF), w - 180.0);
                let arke_ok = self.arke_path.is_some();
                let blabel = if arke_ok { "✓ Instalado" } else { "Não instalado" };
                let bw = ui.text_w(blabel, 10.5, 600) + 16.0;
                self.badge(ui, w - bw - 14.0, y + 11.0, blabel, arke_ok);
                ui.text(14.0, y + 33.0, "Explorador rápido e moderno que substitui o Windows Explorer na dock.", 11.5, 400, white(0xA4), w - 28.0);
                if arke_ok {
                    ui.text_mid(14.0, y + 63.0, "Usar Arke como Finder", 12.0, 500, white(0xE0), 220.0);
                    ui.switch(ID_USE_ARKE, w - 50.0, y + 53.0, self.use_arke);
                } else {
                    let (btn_lbl, hint) = match dl_state {
                        DlState::Idle => ("Baixar e instalar", "Fonte oficial: github.com/Koimsurai/Arke"),
                        DlState::Downloading => ("Baixando…", "Aguarde o download do arke-setup.exe…"),
                        DlState::Launched => ("Instalador aberto", "Conclua a instalação e clique em Verificar novamente."),
                        DlState::Failed(_) => ("Tentar novamente", "Falha ao baixar — clique para tentar de novo."),
                    };
                    self.button(ui, ID_INSTALL_ARKE, 14.0, y + 51.0, 146.0, 24.0, btn_lbl, true);
                    ui.text_mid(170.0, y + 63.0, hint, 11.0, 400, white(0x90), w - 184.0);
                }
                y += ch + 10.0;

                // Card: PowerToys Peek
                let ch2 = 84.0;
                self.card(ui, 0.0, y, w, ch2);
                ui.text(14.0, y + 12.0, "PowerToys Peek (Quick Look)", 14.0, 600, white(0xFF), w - 180.0);
                let pt_ok = self.powertoys_path.is_some();
                let pt_lbl = if pt_ok { "✓ Instalado" } else { "Opcional" };
                let ptw = ui.text_w(pt_lbl, 10.5, 600) + 16.0;
                self.badge(ui, w - ptw - 14.0, y + 11.0, pt_lbl, pt_ok);
                ui.text(14.0, y + 33.0, "Pré-visualização instantânea de fotos, PDFs e vídeos (Ctrl+Espaço).", 11.5, 400, white(0xA4), w - 28.0);
                if pt_ok {
                    ui.text_mid(14.0, y + 63.0, "Ative o módulo Peek dentro do PowerToys (Ctrl+Espaço).", 11.5, 400, white(0xA4), w - 28.0);
                } else {
                    self.button(ui, ID_INSTALL_POWERTOYS, 14.0, y + 51.0, 146.0, 24.0, "Abrir download", false);
                    ui.text_mid(170.0, y + 63.0, "Página oficial da Microsoft no GitHub.", 11.0, 400, white(0x90), w - 184.0);
                }
                y += ch2 + 10.0;

                self.button(ui, ID_RECHECK, 0.0, y, 152.0, 26.0, "Verificar novamente", false);
                y += 30.0;
            }
            2 => {
                ui.text(0.0, y, "Teclas e busca", 20.0, 700, white(0xFF), w);
                y += 28.0;
                y += ui.text_wrap(0.0, y, "Ajuste os atalhos para a experiência ficar mais próxima do macOS Tahoe.", 12.5, 400, white(0xB8), w);
                y += 16.0;

                y += self.toggle_card(
                    ui, ID_WIN_SPOTLIGHT, 0.0, y, w,
                    "Tecla Windows abre o painel Applications",
                    "Intercepta um toque simples na tecla Windows para abrir a busca Tahoe.",
                    self.win_spotlight,
                ) + 10.0;
                y += self.toggle_card(
                    ui, ID_ALT_SPACE, 0.0, y, w,
                    "Alt+Espaço abre a busca",
                    "Atalho alternativo rápido em qualquer janela.",
                    self.spotlight_hotkey,
                ) + 10.0;
                y += self.toggle_card(
                    ui, ID_SWITCHER, 0.0, y, w,
                    "Alt+Tab no estilo Mac (Cmd+Tab)",
                    "Troque entre apps com prévia limpa e translúcida.",
                    self.app_switcher,
                ) + 10.0;
            }
            _ => {
                ui.text(0.0, y, "Tudo pronto", 20.0, 700, white(0xFF), w);
                y += 28.0;
                y += ui.text_wrap(0.0, y, "Você pode reabrir este assistente a qualquer momento em Configurações.", 12.5, 400, white(0xB8), w);
                y += 16.0;

                y += self.toggle_card(
                    ui, ID_SECONDARY_DOCKS, 0.0, y, w,
                    "Dock em todos os monitores",
                    "Mostra uma dock na parte inferior de cada tela conectada.",
                    self.secondary_docks,
                ) + 10.0;
                y += self.toggle_card(
                    ui, ID_UPDATE_CHECK, 0.0, y, w,
                    "Atualizações automáticas (OTA)",
                    "Verifica novas versões no GitHub a cada 10 minutos.",
                    self.update_check,
                ) + 14.0;

                let arke_txt = if self.arke_path.is_some() { "✓ Arke pronto" } else { "• Arke: usando Windows Explorer" };
                let pt_txt = if self.powertoys_path.is_some() { "✓ PowerToys Peek pronto" } else { "• PowerToys Peek: não instalado" };
                self.card(ui, 0.0, y, w, 52.0);
                ui.text_mid(14.0, y + 18.0, arke_txt, 12.0, 500, white(0xD8), w - 28.0);
                ui.text_mid(14.0, y + 36.0, pt_txt, 12.0, 500, white(0xD8), w - 28.0);
                y += 60.0;
            }
        }

        // Minimum body height so footer stays aligned across steps
        if y < 276.0 {
            y = 276.0;
        }
        ui.divider(y + 8.0);
        y += 22.0;

        // Footer: progress dots + Skip / Back / Next
        let dot_cy = y + 14.0;
        for i in 0..STEPS {
            let cx = 6.0 + i as f32 * 14.0;
            let col = if i == self.step { (ACCENT.0, ACCENT.1, ACCENT.2, 255) } else { white(0x40) };
            ui.circle(cx, dot_cy, if i == self.step { 4.0 } else { 3.0 }, col);
        }

        let next_lbl = if self.step + 1 == STEPS { "Começar" } else { "Continuar" };
        self.button(ui, ID_NEXT, w - 106.0, y, 106.0, 28.0, next_lbl, true);
        if self.step > 0 {
            self.button(ui, ID_BACK, w - 200.0, y, 86.0, 28.0, "Voltar", false);
        } else {
            self.button(ui, ID_SKIP, w - 200.0, y, 86.0, 28.0, "Pular", false);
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
                    if self.step == 1 {
                        self.recheck();
                    }
                    Cmd::None
                } else {
                    push(Ev::FinishSetup);
                    Cmd::Close
                }
            }
            ID_RECHECK => {
                self.recheck();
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
            ID_USE_ARKE => {
                self.use_arke = !self.use_arke;
                self.emit_bool(Key::UseArke, self.use_arke);
                Cmd::None
            }
            ID_INSTALL_ARKE => {
                self.start_arke_download();
                Cmd::None
            }
            ID_INSTALL_POWERTOYS => {
                shell::launch(POWERTOYS_URL);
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
            ID_SECONDARY_DOCKS => {
                self.secondary_docks = !self.secondary_docks;
                self.emit_bool(Key::SecondaryDocks, self.secondary_docks);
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
