//! Painel rápido (Ctrl+Alt+H): busca, fila, playlists e recentes por cima de
//! tudo, sem abrir o app. Fica criado escondido; o atalho mostra/esconde e,
//! perdendo o foco (clicou fora), some sozinho.

use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder, WindowEvent};

pub const LABEL: &str = "launcher";
const W: f64 = 680.0;
const H: f64 = 520.0;

fn ensure(app: &AppHandle) -> Result<WebviewWindow, String> {
    if let Some(w) = app.get_webview_window(LABEL) {
        return Ok(w);
    }
    let w = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("launcher.html".into()))
        .title("Harle Player — Busca rápida")
        .inner_size(W, H)
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .visible(false)
        .focused(false)
        .build()
        .map_err(|e| e.to_string())?;
    let me = w.clone();
    w.on_window_event(move |e| {
        if let WindowEvent::Focused(false) = e {
            let _ = me.hide();
        }
    });
    Ok(w)
}

/// Cria escondido (o 1º Ctrl+Alt+H abre na hora, sem esperar a página carregar).
pub fn preload(app: &AppHandle) {
    let _ = ensure(app);
}

/// Mostra no monitor onde está o mouse, um pouco acima do meio; ou esconde.
pub fn toggle(app: &AppHandle) -> Result<(), String> {
    let w = ensure(app)?;
    if w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false) {
        return w.hide().map_err(|e| e.to_string());
    }
    let mon = app
        .cursor_position()
        .ok()
        .and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    if let Some(m) = mon {
        let scale = m.scale_factor();
        let size = m.size().to_logical::<f64>(scale);
        let pos = m.position().to_logical::<f64>(scale);
        let _ = w.set_position(tauri::LogicalPosition::new(pos.x + (size.width - W) / 2.0, pos.y + size.height * 0.16));
    }
    w.show().map_err(|e| e.to_string())?;
    let _ = w.set_focus();
    let _ = app.emit_to(LABEL, "launcher-open", ());
    Ok(())
}
