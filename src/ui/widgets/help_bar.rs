use ratatui::{
    Frame,
    layout::Rect,
    style::Color,
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Padding, Paragraph, Wrap},
};

use crate::app::App;
use crate::i18n::{self, Key};
use crate::theme::Theme;
use crate::ui::tabs::Tab;

/// Filas y columnas que ocupa el marco (borde + margen interior horizontal):
/// `height_for` y `render` tienen que descontar lo mismo para no cortar atajos.
const FRAME_ROWS: u16 = 2;
const FRAME_COLS: u16 = 4;

/// Marco de la barra: mismo borde que los paneles del tablero, para que no
/// quede pegada al recuadro principal, con un espacio de margen a cada lado.
/// Con un aviso activo el borde toma el color de su estado.
fn frame_block<'a>(theme: &Theme, border: Color) -> Block<'a> {
    Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Plain)
        .border_style(theme.style_for_color(border))
        .padding(Padding::horizontal(1))
        .style(theme.base_style())
}

/// Barra inferior: capuchones de tecla contextuales según la sección
/// activa. Un aviso reciente la ocupa hasta la próxima tecla.
pub fn render(frame: &mut Frame, area: Rect, app: &App) {
    let theme = &app.theme;
    if let Some((message, status)) = &app.toast {
        let line = Line::from(vec![
            Span::styled(i18n::t(app.lang, Key::HbNotice), theme.plate_style(theme.color_for(*status))),
            Span::styled(format!(" {message}"), theme.style_for(*status)),
        ]);
        let block = frame_block(theme, theme.color_for(*status));
        frame.render_widget(Paragraph::new(line).wrap(Wrap { trim: true }).block(block), area);
        return;
    }
    frame.render_widget(Paragraph::new(Line::from(build_spans(app))).wrap(Wrap { trim: true }).block(frame_block(theme, theme.border)), area);
}

/// Tope de líneas de texto de la barra: el resto del alto es del tablero.
const MAX_LINES: u16 = 3;

/// Cuántas filas necesita la barra para no cortar atajos. Se acomoda pieza por
/// pieza, como el wrap: dividir el total de caracteres por el ancho ignora el
/// hueco que deja cada salto y, por una línea de menos, se perdía `Q`.
pub fn height_for(app: &App, width: u16) -> u16 {
    let usable = width.saturating_sub(FRAME_COLS).max(1) as usize;
    let lines = match &app.toast {
        Some((message, _)) => {
            let text = format!("{} {message}", i18n::t(app.lang, Key::HbNotice));
            wrapped_lines(text.split_inclusive(' ').map(String::from), usable)
        }
        // Cada atajo son dos spans (capuchón + acción) que el wrap no separa.
        None => wrapped_lines(build_spans(app).chunks(2).map(|s| s.iter().map(|s| s.content.as_ref()).collect()), usable),
    };
    lines.min(MAX_LINES as usize) as u16 + FRAME_ROWS
}

/// Líneas que ocupan las piezas indivisibles `pieces` en `usable` columnas. El
/// espacio inicial se recorta al empezar una línea; los finales pueden quedar
/// afuera del ancho.
fn wrapped_lines(pieces: impl Iterator<Item = String>, usable: usize) -> usize {
    let mut lines = 1;
    let mut used = 0;
    for piece in pieces {
        let needed = piece.trim_end_matches(' ').chars().count();
        if used > 0 && used + needed > usable {
            lines += 1;
            used = 0;
        }
        let piece = if used == 0 { piece.trim_start_matches(' ') } else { &piece };
        used += piece.chars().count();
        // Una pieza más ancha que la barra se parte en varias líneas.
        let solid = piece.trim_end_matches(' ').chars().count();
        if solid > usable {
            lines += (solid - 1) / usable;
            used = (solid - 1) % usable + 1;
        }
    }
    lines
}

fn build_spans(app: &App) -> Vec<Span<'static>> {
    let theme = &app.theme;
    let lang = app.lang;

    let mut spans = vec![
        key(theme, "TAB", theme.accent_secondary),
        label(theme, i18n::t(lang, Key::HbView)),
        key(theme, "1-5", theme.accent_secondary),
        label(theme, i18n::t(lang, Key::HbJump)),
        key(theme, "↑↓", theme.accent_secondary),
        label(theme, i18n::t(lang, Key::HbNavigate)),
    ];

    spans.extend(match app.active_tab {
        Tab::Catalog => vec![
            key(theme, "/", theme.accent_secondary),
            label(theme, i18n::t(lang, Key::HbFilter)),
            key(theme, "I", theme.info),
            label(theme, i18n::t(lang, Key::HbInfo)),
            key(theme, "⇧I", theme.accent_primary),
            label(theme, i18n::t(lang, Key::HbInstall)),
            key(theme, "⇧A", theme.accent_primary),
            label(theme, i18n::t(lang, Key::HbInstallAlt)),
            key(theme, "?", theme.info),
            label(theme, i18n::t(lang, Key::HbToolHelp)),
            key(theme, "Enter", theme.ok),
            label(theme, i18n::t(lang, Key::HbSelect)),
        ],
        Tab::Scan => vec![
            key(theme, "N", theme.accent_primary),
            label(theme, i18n::t(lang, Key::HbRun)),
            key(theme, "?", theme.info),
            label(theme, i18n::t(lang, Key::HbToolHelp)),
            key(theme, "⇧R", theme.accent_secondary),
            label(theme, i18n::t(lang, Key::HbRerun)),
            key(theme, "X", theme.warning),
            label(theme, i18n::t(lang, Key::HbClear)),
        ],
        Tab::Logs => vec![
            key(theme, "Enter", theme.ok),
            label(theme, i18n::t(lang, Key::HbView)),
            key(theme, "R", theme.accent_secondary),
            label(theme, i18n::t(lang, Key::HbRefresh)),
        ],
        Tab::SystemCheck => vec![
            key(theme, "R", theme.accent_secondary),
            label(theme, i18n::t(lang, Key::HbRecheck)),
        ],
        Tab::Overview => vec![
            key(theme, "R", theme.accent_secondary),
            label(theme, i18n::t(lang, Key::HbRefresh)),
        ],
    });

    spans.push(key(theme, "C", theme.accent_primary));
    spans.push(label(theme, i18n::t(lang, Key::HbConfig)));
    spans.push(key(theme, "H", theme.accent_secondary));
    spans.push(label(theme, i18n::t(lang, Key::SidebarHelp)));
    spans.push(key(theme, "Q", theme.error));
    spans.push(label(theme, i18n::t(lang, Key::HbQuit)));

    spans
}

/// Espacio de no corte: el wrap de ratatui no parte líneas ahí, así cada
/// atajo (capuchón + acción, aunque la acción tenga varias palabras) queda
/// entero en una línea y sólo se corta entre atajos.
const NBSP: char = '\u{a0}';

fn key(theme: &Theme, text: &str, color: Color) -> Span<'static> {
    Span::styled(format!(" {text}{NBSP}"), theme.plate_style(color))
}

fn label(theme: &Theme, text: &str) -> Span<'static> {
    let glued = text.replace(' ', &NBSP.to_string());
    Span::styled(format!("{NBSP}{glued}   "), theme.label_style())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Reload;
    use crate::config::Config;
    use crate::i18n::Lang;
    use crate::setup::SystemCheckState;
    use crate::theme::Status;
    use crate::tools::Env;
    use ratatui::{Terminal, backend::TestBackend};
    use tokio::sync::watch;

    fn app() -> App {
        let config = Config::default();
        let (config_tx, _rx) = watch::channel(config.clone());
        let env = Env { fixtures: true };
        let check = SystemCheckState::new(Lang::default(), env);
        App::new(config, Reload { config: config_tx }, env, check)
    }

    /// Líneas con texto al dibujar la barra con más alto que `MAX_LINES`.
    fn drawn_lines(app: &App, width: u16) -> usize {
        let mut terminal = Terminal::new(TestBackend::new(width, 8)).unwrap();
        terminal.draw(|f| render(f, f.area(), app)).unwrap();
        let buffer = terminal.backend().buffer();
        (1..7).filter(|&y| (1..width - 1).any(|x| !buffer[(x, y)].symbol().trim().is_empty())).count()
    }

    #[test]
    fn el_alto_coincide_con_el_wrap_real() {
        let mut app = app();
        for lang in [Lang::Es, Lang::En] {
            app.lang = lang;
            for tab in Tab::ALL {
                app.active_tab = tab;
                for width in 40..=220 {
                    let expected = drawn_lines(&app, width).min(MAX_LINES as usize) as u16 + FRAME_ROWS;
                    assert_eq!(height_for(&app, width), expected, "{tab:?} a {width} columnas");
                }
            }
        }
    }

    #[test]
    fn el_aviso_reserva_las_lineas_de_su_wrap() {
        let mut app = app();
        let message = "no se pudo escribir la configuración en /un/directorio/bastante/largo/config.toml: permiso denegado";
        app.toast = Some((message.into(), Status::Error));
        for width in 30..=160 {
            let expected = drawn_lines(&app, width).min(MAX_LINES as usize) as u16 + FRAME_ROWS;
            assert_eq!(height_for(&app, width), expected, "{width} columnas");
        }
    }
}
