//! Cosmos por cima da área de trabalho: uma janela transparente, colada no fundo
//! (atrás de todas as outras), que mostra só a Cosmos enquanto o app está
//! minimizado ou na bandeja. Não mexe no papel de parede: o que estiver lá
//! (Wallpaper Engine, Lively, imagem do Windows) continua aparecendo por trás.
//! O mouse passa direto por ela: os ícones da área de trabalho continuam clicáveis.

use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};

pub const LABEL: &str = "cosmos";

fn ensure(app: &AppHandle) -> Result<WebviewWindow, String> {
    if let Some(w) = app.get_webview_window(LABEL) {
        return Ok(w);
    }
    WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html".into()))
        .title("Harle Player — Cosmos")
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .always_on_bottom(true)
        .skip_taskbar(true)
        .focused(false)
        .visible(false)
        .inner_size(1280.0, 720.0)
        .build()
        .map_err(|e| e.to_string())
}

/// Mostra (cobrindo o monitor principal) ou esconde. Escondida, a página para
/// de desenhar sozinha (o navegador pausa janelas invisíveis).
pub fn set(app: &AppHandle, on: bool) -> Result<(), String> {
    if !on {
        VISIBLE.store(false, Ordering::Relaxed);
        if let Some(w) = app.get_webview_window(LABEL) {
            let _ = w.hide();
            let _ = w.set_ignore_cursor_events(true);
        }
        return Ok(());
    }
    let w = ensure(app)?;
    if let Some(m) = app.primary_monitor().ok().flatten() {
        let _ = w.set_position(*m.position());
        let _ = w.set_size(*m.size());
        *PLACE.lock().unwrap() = (m.position().x as f64, m.position().y as f64, m.scale_factor());
    }
    let _ = w.set_ignore_cursor_events(true);
    w.show().map_err(|e| e.to_string())?;
    let _ = w.set_ignore_cursor_events(true);
    VISIBLE.store(true, Ordering::Relaxed);
    watch(app.clone());
    Ok(())
}

// ---------- clique só no disco ----------
// A camada deixa o mouse passar direto (ícones clicáveis). Uma thread olha onde
// está o mouse (~20x/s, só com a camada aberta) e, em cima do disco ou das
// músicas do arco, liga o clique; saiu de cima, volta a deixar passar.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// Retângulos clicáveis em px da página: [x, y, largura, altura].
static HIT: Mutex<Vec<[f64; 4]>> = Mutex::new(Vec::new());
/// Onde a camada está: (x, y em px físicos da tela, escala).
static PLACE: Mutex<(f64, f64, f64)> = Mutex::new((0.0, 0.0, 1.0));
static VISIBLE: AtomicBool = AtomicBool::new(false);
static WATCHING: AtomicBool = AtomicBool::new(false);

pub fn set_hit(rects: Vec<[f64; 4]>) {
    *HIT.lock().unwrap() = rects.into_iter().take(40).collect();
}

/// O ponto (px da página) cai em algum retângulo?
pub fn inside(rects: &[[f64; 4]], x: f64, y: f64) -> bool {
    rects.iter().any(|r| x >= r[0] && y >= r[1] && x <= r[0] + r[2] && y <= r[1] + r[3])
}

#[cfg(windows)]
fn cursor() -> Option<(f64, f64)> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut p = POINT { x: 0, y: 0 };
    (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x as f64, p.y as f64))
}

#[cfg(not(windows))]
fn cursor() -> Option<(f64, f64)> {
    None
}

fn watch(app: AppHandle) {
    if WATCHING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        let mut clickable = false;
        loop {
            if !VISIBLE.load(Ordering::Relaxed) {
                clickable = false;
                std::thread::sleep(std::time::Duration::from_millis(300));
                continue;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
            let Some((cx, cy)) = cursor() else { continue };
            let (ox, oy, scale) = *PLACE.lock().unwrap();
            let now = inside(&HIT.lock().unwrap(), (cx - ox) / scale, (cy - oy) / scale);
            if now != clickable {
                clickable = now;
                if let Some(w) = app.get_webview_window(LABEL) {
                    let _ = w.set_ignore_cursor_events(!now);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::inside;

    #[test]
    fn clique_so_dentro_dos_retangulos() {
        let r = [[100.0, 700.0, 200.0, 200.0], [320.0, 650.0, 180.0, 40.0]];
        assert!(inside(&r, 150.0, 800.0));
        assert!(inside(&r, 330.0, 660.0));
        assert!(!inside(&r, 50.0, 50.0));
        assert!(!inside(&r, 900.0, 500.0));
        assert!(!inside(&[], 10.0, 10.0));
    }
}
