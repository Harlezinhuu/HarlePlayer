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
        if let Some(w) = app.get_webview_window(LABEL) {
            let _ = w.hide();
        }
        return Ok(());
    }
    let w = ensure(app)?;
    if let Some(m) = app.primary_monitor().ok().flatten() {
        let _ = w.set_position(*m.position());
        let _ = w.set_size(*m.size());
    }
    let _ = w.set_ignore_cursor_events(true);
    w.show().map_err(|e| e.to_string())?;
    let _ = w.set_ignore_cursor_events(true);
    Ok(())
}
