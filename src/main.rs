mod app;
mod clock;
mod config;
mod deps;
mod event;
mod i18n;
mod keys;
mod logging;
mod poller;
mod setup;
mod sysmon;
mod theme;
mod tools;
mod ui;

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use app::{App, PendingAction, Reload};
use color_eyre::Result;
use config::Config;
use crossterm::event::{Event, EventStream};
use event::AppEvent;
use futures_util::StreamExt;
use i18n::{Key, Lang};
use setup::{SystemCheckMode, SystemCheckOutcome, SystemCheckState};
use theme::{Status, Theme};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tools::Env;

/// Hay una instalación usando la terminal. Ahí Ctrl+C llega como SIGINT a todo
/// el grupo de procesos: debe cancelar ese comando, no cerrar la TUI.
static INSTALLING: AtomicBool = AtomicBool::new(false);

const USAGE: &str = "voxsecurity-tui: TUI de auditoría de seguridad (uso autorizado)

USO:
    voxsecurity-tui [OPCIONES]

OPCIONES:
    -V, --version    Muestra la versión y sale
    -h, --help       Muestra esta ayuda y sale

ENTORNO:
    VOXSECURITY_FIXTURES=1    Fuerza el modo fixtures (datos simulados, sin ejecutar binarios)";

fn handle_cli_args() -> bool {
    match std::env::args().nth(1).as_deref() {
        Some("-V" | "--version") => {
            println!("voxsecurity-tui {}", env!("CARGO_PKG_VERSION"));
            true
        }
        Some("-h" | "--help") => {
            println!("{USAGE}");
            true
        }
        _ => false,
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    if handle_cli_args() {
        return Ok(());
    }
    color_eyre::install()?;
    let _log_guard = logging::init()?;

    let mut terminal = ratatui::init();
    let result = run(&mut terminal).await;
    // Si la terminal ya se cerró no hay nada que restaurar, y tanto
    // `ratatui::restore` como el `Drop` de `Terminal` lo avisan con `eprintln!`,
    // que sin stderr hace panic y termina el proceso con SIGABRT.
    if let Err(e) = ratatui::try_restore() {
        tracing::warn!(error = %e, "no se pudo restaurar la terminal");
        std::mem::forget(terminal);
    }
    result
}

async fn run(terminal: &mut ratatui::DefaultTerminal) -> Result<()> {
    let (tx, mut rx) = mpsc::channel::<AppEvent>(100);
    let mut input = Input::new(tx.clone());
    input.start();
    spawn_signal_task(tx.clone());

    let env = Env::detect();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        user = %std::env::var("USER").unwrap_or_default(),
        fixtures = env.fixtures,
        "inicio de sesión"
    );

    let (config, config_error) = match Config::load() {
        Ok(Some(config)) => (config, None),
        Ok(None) => (Config::default(), None),
        Err(e) => {
            let message = format!("{e:#}");
            tracing::error!(error = %message, "no se pudo cargar la configuración");
            (Config::default(), Some(message))
        }
    };

    // El wizard de verificación sólo bloquea si hay algo en rojo. Como ningún
    // chequeo es bloqueante (la app es un orquestador y arranca igual), en la
    // práctica se salta; se mantiene por consistencia con la familia VOXPBX.
    let mut system_check = SystemCheckState::new(config.ui.language, env);
    if !system_check.report.all_ok() {
        match run_gate(terminal, &mut rx, &mut system_check).await? {
            GateResult::Continue => {}
            GateResult::Quit => return Ok(()),
        }
    }

    let startup = Startup { config, config_error, env, system_check };
    let result = run_app(terminal, startup, tx, rx, input).await;
    tracing::info!("fin de sesión");
    result
}

struct Input {
    tx: mpsc::Sender<AppEvent>,
    handle: Option<JoinHandle<()>>,
}

impl Input {
    fn new(tx: mpsc::Sender<AppEvent>) -> Self {
        Self { tx, handle: None }
    }

    fn start(&mut self) {
        if self.handle.is_none() {
            self.handle = Some(tokio::spawn(forward_input(EventStream::new(), self.tx.clone())));
        }
    }

    fn stop(&mut self) {
        if let Some(handle) = self.handle.take() {
            handle.abort();
        }
    }

    /// Pide salir sin bloquear el bucle principal, que es quien vacía el canal.
    fn request_shutdown(&self) {
        let tx = self.tx.clone();
        tokio::spawn(async move {
            let _ = tx.send(AppEvent::Shutdown).await;
        });
    }
}

enum GateResult {
    Continue,
    Quit,
}

async fn run_gate(
    terminal: &mut ratatui::DefaultTerminal,
    rx: &mut mpsc::Receiver<AppEvent>,
    state: &mut SystemCheckState,
) -> Result<GateResult> {
    let theme = Theme::default();
    terminal.draw(|frame| ui::setup::render_gate(frame, frame.area(), state, &theme))?;

    while let Some(event) = rx.recv().await {
        match event {
            AppEvent::Key(key) => match state.on_key(key, SystemCheckMode::Gate) {
                SystemCheckOutcome::None => {}
                SystemCheckOutcome::Recheck => state.recheck(),
                SystemCheckOutcome::Continue => return Ok(GateResult::Continue),
                SystemCheckOutcome::Cancel => return Ok(GateResult::Quit),
            },
            AppEvent::Shutdown => return Ok(GateResult::Quit),
            _ => {}
        }
        terminal.draw(|frame| ui::setup::render_gate(frame, frame.area(), state, &theme))?;
    }

    Ok(GateResult::Quit)
}

/// Estado resuelto antes de entrar al panel principal.
struct Startup {
    config: Config,
    /// Error al leer la config existente; se muestra como toast al arrancar.
    config_error: Option<String>,
    env: Env,
    system_check: SystemCheckState,
}

async fn run_app(
    terminal: &mut ratatui::DefaultTerminal,
    startup: Startup,
    tx: mpsc::Sender<AppEvent>,
    mut rx: mpsc::Receiver<AppEvent>,
    mut input: Input,
) -> Result<()> {
    let Startup { config, config_error, env, system_check } = startup;
    let tick_rate = Duration::from_millis(config.ui.tick_rate_ms);
    let (config_tx, config_rx) = watch::channel(config.clone());

    spawn_tick_task(tx.clone(), tick_rate);
    sysmon::spawn(tx.clone());
    poller::spawn(env, config_rx, tx.clone());

    let mut app = App::new(config, Reload { config: config_tx }, env, system_check);
    if let Some(error) = config_error {
        app.toast = Some((
            i18n::t(app.lang, Key::MainConfigLoadErrTemplate).replacen("{}", &error, 1),
            Status::Error,
        ));
    }

    terminal.draw(|frame| ui::draw(frame, &app))?;

    while let Some(event) = rx.recv().await {
        app.on_event(event);

        if let Some(pending) = app.take_pending() {
            match pending {
                PendingAction::RunScan { run_id, program, args } => {
                    tools::runner::spawn(
                        env.fixtures,
                        run_id,
                        program,
                        args,
                        app.config.ui.command_timeout_secs,
                        tx.clone(),
                    );
                }
                PendingAction::Install(cmd) => {
                    // En fixtures no se toca la terminal ni se lanza un
                    // instalador real: sólo se simula y se refresca.
                    let message = if env.fixtures {
                        i18n::t(app.lang, Key::MainFixturesSimulated).to_string()
                    } else {
                        run_install(terminal, &cmd, &mut input, app.lang)
                    };
                    app.toast = Some((message, Status::Info));
                    // Refresco síncrono (no por el canal): mientras `run_install`
                    // bloqueaba el bucle esperando ENTER, las tareas de tick y
                    // poller pudieron llenar el canal. Un `tx.send().await` acá se
                    // auto-bloquearía (el único consumidor es este bucle), dejando
                    // la UI congelada y en blanco. `detect_states` es barato.
                    app.tool_states = tools::detect_states(env);
                }
            }
        }

        if app.should_quit {
            break;
        }
        terminal.draw(|frame| ui::draw(frame, &app))?;
    }

    Ok(())
}

/// Sale de la pantalla alterna, corre el comando de instalación heredando la
/// terminal (para que `sudo` pueda pedir la contraseña), y vuelve a entrar.
fn run_install(
    terminal: &mut ratatui::DefaultTerminal,
    command: &[String],
    input: &mut Input,
    lang: Lang,
) -> String {
    input.stop();
    if let Err(e) = ratatui::try_restore() {
        tracing::warn!(error = %e, "no se pudo restaurar la terminal");
    }
    INSTALLING.store(true, Ordering::SeqCst);

    // `println!` haría panic si la terminal se cerró.
    let mut out = std::io::stdout();
    let _ = writeln!(out, "\n>> {}\n", tools::command_line(command));
    tracing::info!(command = %tools::command_line(command), "instalación iniciada");
    let outcome = tools::run_install(command);
    match &outcome {
        Ok(ok) => tracing::info!(ok, "instalación terminada"),
        Err(e) => tracing::error!(error = %e, "no se pudo ejecutar la instalación"),
    }

    let _ = writeln!(out, "\n{}", i18n::t(lang, Key::MainPressEnterToReturn));
    let mut discard = String::new();
    let _ = std::io::stdin().read_line(&mut discard);

    INSTALLING.store(false, Ordering::SeqCst);
    match ratatui::try_init() {
        Ok(fresh) => {
            *terminal = fresh;
            // El comando pudo haber scrolleado la pantalla primaria: forzamos un
            // repintado completo del buffer nuevo, si no el tablero queda en blanco.
            let _ = terminal.clear();
            input.start();
        }
        Err(e) => {
            tracing::error!(error = %e, "no se pudo recuperar la terminal, se cierra la TUI");
            input.request_shutdown();
        }
    }

    match outcome {
        Ok(true) => i18n::t(lang, Key::MainFixDone).to_string(),
        Ok(false) => i18n::t(lang, Key::MainFixError).to_string(),
        Err(e) => i18n::t(lang, Key::MainFixExecErrTemplate).replacen("{}", &e.to_string(), 1),
    }
}

/// Reenvía las teclas al bucle principal. Si la terminal deja de entregar
/// eventos (error de lectura o fin del stream) se pide salir: sin teclado la
/// TUI no se podría cerrar ni con `q`.
async fn forward_input<S>(mut stream: S, tx: mpsc::Sender<AppEvent>)
where
    S: futures_util::Stream<Item = std::io::Result<Event>> + Unpin,
{
    loop {
        match stream.next().await {
            Some(Ok(Event::Key(key))) => {
                if tx.send(AppEvent::Key(key)).await.is_err() {
                    return;
                }
            }
            Some(Ok(_)) => {}
            Some(Err(e)) => {
                tracing::error!(error = %e, "no se pudo leer el teclado, se cierra la TUI");
                break;
            }
            None => {
                tracing::warn!("la terminal dejó de enviar eventos, se cierra la TUI");
                break;
            }
        }
    }
    let _ = tx.send(AppEvent::Shutdown).await;
}

fn spawn_tick_task(tx: mpsc::Sender<AppEvent>, tick_rate: Duration) {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(tick_rate);
        loop {
            interval.tick().await;
            if tx.send(AppEvent::Tick).await.is_err() {
                break;
            }
        }
    });
}

/// SIGTERM, SIGHUP y SIGINT por `kill` no llegan como teclas: sin esto el
/// proceso muere sin restaurar la terminal ni cortar la corrida en curso.
fn spawn_signal_task(tx: mpsc::Sender<AppEvent>) {
    use tokio::signal::unix::{SignalKind, signal};
    tokio::spawn(async move {
        let (Ok(mut term), Ok(mut hup), Ok(mut int)) = (
            signal(SignalKind::terminate()),
            signal(SignalKind::hangup()),
            signal(SignalKind::interrupt()),
        ) else {
            return;
        };
        loop {
            tokio::select! {
                _ = term.recv() => break,
                _ = hup.recv() => break,
                _ = int.recv() => if !INSTALLING.load(Ordering::SeqCst) { break },
            }
        }
        let _ = tx.send(AppEvent::Shutdown).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::{KeyCode, KeyEvent};

    #[tokio::test]
    async fn pide_salir_si_la_terminal_deja_de_entregar_eventos() {
        let events = vec![
            Ok(Event::Key(KeyEvent::from(KeyCode::Char('a')))),
            Err(std::io::Error::other("terminal cerrada")),
        ];
        let (tx, mut rx) = mpsc::channel(8);
        forward_input(futures_util::stream::iter(events), tx).await;
        assert!(matches!(rx.recv().await, Some(AppEvent::Key(_))));
        assert!(matches!(rx.recv().await, Some(AppEvent::Shutdown)));
        assert!(rx.recv().await.is_none());

        let (tx, mut rx) = mpsc::channel(8);
        forward_input(futures_util::stream::iter(Vec::<std::io::Result<Event>>::new()), tx).await;
        assert!(matches!(rx.recv().await, Some(AppEvent::Shutdown)));
    }
}
