//! Modo jogo: enquanto um app em tela cheia (jogo, vídeo em tela cheia) está
//! na frente, o Harle Player para todo o visual pra não roubar FPS — a música
//! continua. Vale pra tela cheia exclusiva e pra "janela sem bordas" (o jeito
//! que o Valorant e a maioria dos jogos rodam hoje).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tauri::{AppHandle, Emitter};

static ACTIVE: AtomicBool = AtomicBool::new(false);

/// Tem jogo em tela cheia agora?
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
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

#[cfg(windows)]
fn foreground_fullscreen() -> bool {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST};
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
    };
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() || IsWindowVisible(hwnd) == 0 || IsIconic(hwnd) != 0 {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if pid == GetCurrentProcessId() {
            return false; // o próprio Harle (ex.: em tela cheia de propósito)
        }
        let mut buf = [0u16; 128];
        let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        if n > 0 && is_shell_class(&String::from_utf16_lossy(&buf[..n as usize])) {
            return false;
        }
        let mut r: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut r) == 0 {
            return false;
        }
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi: MONITORINFO = std::mem::zeroed();
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(mon, &mut mi) == 0 {
            return false;
        }
        let m = mi.rcMonitor;
        covers((r.left, r.top, r.right, r.bottom), (m.left, m.top, m.right, m.bottom))
    }
}

#[cfg(not(windows))]
fn foreground_fullscreen() -> bool {
    false
}

/// Confere a cada 1,5 s. Só troca de estado depois de 2 leituras iguais seguidas
/// (um alt-tab rápido não fica ligando e desligando o visual).
pub fn start(app: AppHandle) {
    std::thread::spawn(move || {
        let mut last = false;
        loop {
            std::thread::sleep(Duration::from_millis(1500));
            let now = foreground_fullscreen();
            if now != last {
                last = now;
                continue;
            }
            if now != ACTIVE.load(Ordering::Relaxed) {
                ACTIVE.store(now, Ordering::Relaxed);
                let _ = app.emit("game-mode", now);
            }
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
    fn area_de_trabalho_nao_e_jogo() {
        assert!(is_shell_class("Progman"));
        assert!(is_shell_class("WorkerW"));
        assert!(!is_shell_class("UnrealWindow"));
    }
}
