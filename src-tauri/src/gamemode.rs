//! Modo jogo: enquanto um app em tela cheia (jogo, vídeo em tela cheia) está
//! na frente, o Harle Player para todo o visual pra não roubar FPS — a música
//! continua. Vale pra tela cheia exclusiva e pra "janela sem bordas" (o jeito
//! que o Valorant e a maioria dos jogos rodam hoje).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter};

static ACTIVE: AtomicBool = AtomicBool::new(false);
/// A área de trabalho está escondida atrás de outra janela (maximizada ou em
/// tela cheia)? Aí o wallpaper não aparece: igual ao Wallpaper Engine, ele pausa.
static COVERED: AtomicBool = AtomicBool::new(false);
/// Notebook fora da tomada?
static BATTERY: AtomicBool = AtomicBool::new(false);

/// Tem jogo em tela cheia agora?
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

/// (jogo em tela cheia, área de trabalho coberta, na bateria)
pub fn state() -> (bool, bool, bool) {
    (ACTIVE.load(Ordering::Relaxed), COVERED.load(Ordering::Relaxed), BATTERY.load(Ordering::Relaxed))
}

/// Janela maximizada cobre a área útil (o Windows deixa ~8 px pra fora em cada lado).
pub fn covers_work(win: (i32, i32, i32, i32), work: (i32, i32, i32, i32)) -> bool {
    const T: i32 = 2;
    win.0 <= work.0 + T && win.1 <= work.1 + T && win.2 >= work.2 - T && win.3 >= work.3 - T
}

/// A janela cobre o monitor inteiro? (retângulos: esquerda, topo, direita, base)
pub fn covers(win: (i32, i32, i32, i32), mon: (i32, i32, i32, i32)) -> bool {
    win.0 <= mon.0 && win.1 <= mon.1 && win.2 >= mon.2 && win.3 >= mon.3
}

/// Janelas do próprio Windows que ocupam a tela toda mas não são jogo.
pub fn is_shell_class(class: &str) -> bool {
    matches!(
        class,
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "Windows.UI.Core.CoreWindow" | "XamlExplorerHostIslandWindow"
    )
}

/// (janela da frente em tela cheia, área de trabalho do monitor principal coberta)
#[cfg(windows)]
fn foreground() -> (bool, bool) {
    use windows_sys::Win32::Foundation::{POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST, MONITOR_DEFAULTTOPRIMARY,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed,
    };
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
            return (false, false);
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == GetCurrentProcessId() {
            return (false, false); // o próprio Harle (ex.: em tela cheia de propósito)
        }
        let mut buf = [0u16; 128];
        let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if n > 0 && is_shell_class(&String::from_utf16_lossy(&buf[..n as usize])) {
            return (false, false);
        }
        let mut r: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut r) == 0 {
            return (false, false);
        }
        let win = (r.left, r.top, r.right, r.bottom);
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return (false, false);
        }
        let m = mi.rcMonitor;
        let full = covers(win, (m.left, m.top, m.right, m.bottom));
        // o wallpaper fica no monitor principal: só conta se a janela estiver nele
        let primary = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let w = mi.rcWork;
        let covered = mon == primary && (full || IsZoomed(hwnd) != 0 || covers_work(win, (w.left, w.top, w.right, w.bottom)));
        (full, covered)
    }
}

#[cfg(not(windows))]
fn foreground() -> (bool, bool) {
    (false, false)
}

#[cfg(windows)]
fn on_battery() -> bool {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    unsafe {
        let mut st: SYSTEM_POWER_STATUS = std::mem::zeroed();
        // ACLineStatus: 0 = bateria, 1 = tomada, 255 = desconhecido (desktop)
        GetSystemPowerStatus(&mut st) != 0 && st.ACLineStatus == 0
    }
}

#[cfg(not(windows))]
fn on_battery() -> bool {
    false
}

/// Jogo rodando: o Harle fica com prioridade abaixo do normal (o processador
/// atende o jogo primeiro). A música não sofre: o áudio já vai num buffer.
#[cfg(windows)]
fn set_low_priority(low: bool) {
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS, NORMAL_PRIORITY_CLASS};
    unsafe {
        SetPriorityClass(GetCurrentProcess(), if low { BELOW_NORMAL_PRIORITY_CLASS } else { NORMAL_PRIORITY_CLASS });
    }
}

#[cfg(not(windows))]
fn set_low_priority(_low: bool) {}

/// Confere a cada 1,5 s. Só troca de estado depois de 2 leituras iguais seguidas
/// (um alt-tab rápido não fica ligando e desligando o visual).
pub fn start(app: AppHandle) {
    std::thread::spawn(move || {
        let mut last = (false, false);
        let mut tick = 0u32;
        loop {
            std::thread::sleep(Duration::from_millis(1500));
            let now = foreground();
            let stable = now == last;
            last = now;
            if stable {
                if now.0 != ACTIVE.load(Ordering::Relaxed) {
                    ACTIVE.store(now.0, Ordering::Relaxed);
                    set_low_priority(now.0);
                    let _ = app.emit("game-mode", now.0);
                }
                if now.1 != COVERED.load(Ordering::Relaxed) {
                    COVERED.store(now.1, Ordering::Relaxed);
                    let _ = app.emit("desktop-covered", now.1);
                }
            }
            // bateria muda devagar: confere a cada ~15 s
            if tick % 10 == 0 {
                let b = on_battery();
                if b != BATTERY.load(Ordering::Relaxed) {
                    BATTERY.store(b, Ordering::Relaxed);
                    let _ = app.emit("power-battery", b);
                }
            }
            tick = tick.wrapping_add(1);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tela_cheia_e_sem_bordas() {
        let mon = (0, 0, 1920, 1080);
        assert!(covers((0, 0, 1920, 1080), mon)); // sem bordas
        assert!(covers((-8, -8, 1928, 1088), mon)); // maximizada com borda escondida
        assert!(!covers((0, 0, 1920, 1040), mon)); // janela maximizada comum (barra de tarefas aparece)
        assert!(!covers((100, 100, 900, 700), mon));
        let segundo = (1920, 0, 4480, 1440);
        assert!(covers((1920, 0, 4480, 1440), segundo));
        assert!(!covers((0, 0, 1920, 1080), segundo));
    }

    #[test]
    fn maximizada_cobre_a_area_util() {
        let work = (0, 0, 1920, 1040); // sem a barra de tarefas
        assert!(covers_work((-8, -8, 1928, 1048), work)); // maximizada
        assert!(covers_work((0, 0, 1920, 1080), work)); // tela cheia também cobre
        assert!(!covers_work((0, 0, 960, 1040), work)); // encaixada na metade
        assert!(!covers_work((200, 100, 1400, 900), work));
    }

    #[test]
    fn area_de_trabalho_nao_e_jogo() {
        assert!(is_shell_class("Progman"));
        assert!(is_shell_class("WorkerW"));
        assert!(!is_shell_class("UnrealWindow"));
    }
}
