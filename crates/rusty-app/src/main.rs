//! Rusty Player — reproductor M3U/Xtream para Windows y Linux.
//!
//! Primer arranque: pide una lista M3U (detecta el formato `get.php` de los
//! paneles tipo Magma/Smarters y acepta cualquier otra). Después imita el
//! lenguaje visual del reproductor original: cabecera con degradé, pestañas
//! Favoritos/Todos y tarjetas blancas sobre una hoja clara.

use eframe::egui;
use egui::{Align, Align2, Color32, FontId, Rect, Response, RichText, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2};
use rusty_core::model::{Category, Episode, MediaType, MovieInfo, Playlist, Series, SeriesInfo, Stream};
use rusty_core::{m3u, xtream};
use rusty_player::{EmbeddedPlayer, PlayRequest, PlaybackEngine};
use rusty_store::{Database, HistoryEntry};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use url::Url;

mod resolvers;

// ---------------------------------------------------------------------------
// Paleta (marca propia, inspirada en el degradé rojo→ámbar del original)
// ---------------------------------------------------------------------------

const GRADIENT_TOP: Color32 = Color32::from_rgb(150, 47, 34);
const GRADIENT_MID: Color32 = Color32::from_rgb(196, 85, 31);
const GRADIENT_BOTTOM: Color32 = Color32::from_rgb(239, 162, 58);
const SHEET: Color32 = Color32::from_rgb(13, 12, 11);
const CARD: Color32 = Color32::from_rgb(33, 29, 26);
const CARD2: Color32 = Color32::from_rgb(42, 37, 33);
const CARD_BORDER: Color32 = Color32::from_rgb(46, 40, 35);
const RUST: Color32 = Color32::from_rgb(239, 162, 58);
const MUTED: Color32 = Color32::from_rgb(167, 157, 145);
const AMBER: Color32 = Color32::from_rgb(239, 162, 58);
const DARK_BAR: Color32 = Color32::from_rgb(19, 17, 16);
const SIDEBAR_BG: Color32 = Color32::from_rgb(19, 17, 16);
const SURFACE: Color32 = Color32::from_rgb(25, 22, 20);
const WHITE: Color32 = Color32::from_rgb(246, 240, 232);
const LIVE_RED: Color32 = Color32::from_rgb(229, 72, 77);
const GREEN: Color32 = Color32::from_rgb(61, 220, 151);
const HERO_DARK: Color32 = Color32::from_rgb(18, 14, 13);

fn main() -> eframe::Result<()> {
    let db = match Database::open(data_dir().join("rusty-player.db")) {
        Ok(db) => db,
        Err(error) => {
            eprintln!("No se pudo abrir la base, se usa memoria: {error}");
            Database::open_in_memory().expect("SQLite en memoria")
        }
    };

    let autoplay = std::env::args()
        .position(|arg| arg == "--autoplay")
        .and_then(|index| std::env::args().nth(index + 1))
        .and_then(|value| value.parse::<i64>().ok());

    let direct_id = std::env::args()
        .position(|arg| arg == "--play-id")
        .and_then(|index| std::env::args().nth(index + 1))
        .and_then(|value| value.parse::<i64>().ok());
    let direct_name = std::env::args()
        .position(|arg| arg == "--play-name")
        .and_then(|index| std::env::args().nth(index + 1))
        .unwrap_or_else(|| "Canal".to_string());
    let initial_section = std::env::args()
        .position(|arg| arg == "--section")
        .and_then(|index| std::env::args().nth(index + 1))
        .unwrap_or_default();
    let initial_series = std::env::args()
        .position(|arg| arg == "--series")
        .and_then(|index| std::env::args().nth(index + 1))
        .and_then(|value| value.parse::<i64>().ok());
    let initial_movie = std::env::args()
        .position(|arg| arg == "--movie")
        .and_then(|index| std::env::args().nth(index + 1))
        .and_then(|value| value.parse::<i64>().ok());
    let start_mini = std::env::args().any(|arg| arg == "--mini");
    let start_fullscreen = std::env::args().any(|arg| arg == "--fullscreen");
    let start_channels = std::env::args().any(|arg| arg == "--channels");
    let start_detached = std::env::args().any(|arg| arg == "--detach");
    let play_episode = std::env::args()
        .position(|arg| arg == "--play-episode")
        .and_then(|index| std::env::args().nth(index + 1))
        .and_then(|value| {
            let mut parts = value.split([':', ',']);
            Some((
                parts.next()?.parse().ok()?,
                parts.next()?.parse().ok()?,
                parts.next()?.parse().ok()?,
            ))
        });

    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1440.0, 900.0])
        .with_min_inner_size([1000.0, 650.0])
        .with_title("Rusty Player")
        // En Wayland la taskbar/título se resuelven por app_id + .desktop;
        // en X11/Windows además se usa el icono de la ventana.
        .with_app_id("rusty-player");
    if let Some(icon) = app_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "Rusty Player",
        options,
        Box::new(move |cc| {
            egui_extras::install_image_loaders(&cc.egui_ctx);
            cc.egui_ctx.set_visuals(egui::Visuals::light());
            Ok(Box::new(RustyApp::new(
                cc,
                db,
                autoplay,
                direct_id.map(|id| (id, direct_name)),
                initial_section,
                initial_series,
                initial_movie,
                start_mini,
                start_fullscreen,
                start_channels,
                start_detached,
                play_episode,
            )))
        }),
    )
}

/// Icono de la ventana (título/taskbar). Se embebe en el binario para que no
/// dependa de que el tema del sistema tenga instalado el PNG.
fn app_icon() -> Option<egui::IconData> {
    let bytes = include_bytes!("../../../packaging/rusty-player.png");
    let image = image::load_from_memory(bytes).ok()?.to_rgba8();
    let (width, height) = image.dimensions();
    Some(egui::IconData {
        rgba: image.into_raw(),
        width,
        height,
    })
}

fn data_dir() -> PathBuf {
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_default()
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share"))
            })
            .unwrap_or_default()
    };
    let dir = base.join("rusty-player");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

// ---------------------------------------------------------------------------
// Estado
// ---------------------------------------------------------------------------

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Catalog {
    live_categories: Vec<Category>,
    live: Vec<Stream>,
    vod_categories: Vec<Category>,
    vod: Vec<Stream>,
    series_categories: Vec<Category>,
    series: Vec<Series>,
}

enum Message {
    Catalog(Box<Catalog>),
    Error(String),
    PlayUrl {
        title: String,
        url: String,
        headers: Vec<(String, String)>,
    },
    /// El generador de tokens no devolvió una URL: se reintenta en silencio.
    PlayFailed,
    /// El episodio no tiene ningún servidor reproducible.
    PlayError(String),
}

enum SeriesMessage {
    Attempt { attempt: u32, total: u32 },
    Info(Box<SeriesInfo>),
    Error(String),
}

enum MovieMessage {
    Attempt { attempt: u32, total: u32 },
    Info(Box<MovieInfo>),
    Error(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DetachedCommand {
    Expand,
    Stop,
}

#[derive(Clone)]
struct SeriesQueue {
    series: Series,
    info: SeriesInfo,
}

#[derive(Default)]
struct DetachedState {
    title: String,
    status: String,
    is_live: bool,
    position: f64,
    duration: f64,
    texture: Option<egui::TextureId>,
    command: Option<DetachedCommand>,
    close_requested: bool,
}

#[derive(Default)]
struct Form {
    url: String,
    name: String,
    username: String,
    password: String,
    stream_base: String,
    xtream: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Tab {
    Favorites,
    All,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Section {
    Live,
    Movies,
    Series,
    History,
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
enum Icon {
    Menu,
    Search,
    Grid,
    List,
    Reload,
    Settings,
    Heart,
    HeartFilled,
    Play,
    Pause,
    Stop,
    Minus,
    Plus,
    MiniPlayer,
}

struct RustyApp {
    ctx: egui::Context,
    db: Database,
    playlists: Vec<Playlist>,
    selected: Option<i64>,
    catalog: Option<Catalog>,
    section: Section,
    tab: Tab,
    category: Option<i64>,
    search: String,
    grid: bool,
    only_direct: bool,
    settings_open: bool,
    about_open: bool,
    status: String,
    busy: bool,
    receiver: Option<mpsc::Receiver<Message>>,
    play_receiver: Option<mpsc::Receiver<Message>>,
    device_id: String,
    favorites: Vec<i64>,
    favorites_revision: u64,
    filtered_items: Vec<Stream>,
    filter_key: String,
    engine: EmbeddedPlayer,
    paused: bool,
    volume: f32,
    video_texture: Option<egui::TextureHandle>,
    video_generation: u64,
    player_open: bool,
    play_started_at: Instant,
    retry_at: Option<Instant>,
    retry_count: u32,
    current: Option<String>,
    current_stream: Option<Stream>,
    series_queue: Option<SeriesQueue>,
    auto_next_at: Option<Instant>,
    auto_next_stream: Option<Stream>,
    current_position: f64,
    current_duration: f64,
    pending_start: Option<f64>,
    last_progress_save: Instant,
    last_state_poll: Instant,
    history: Vec<HistoryEntry>,
    detail_series: Option<Series>,
    series_info: Option<SeriesInfo>,
    series_loading: bool,
    series_attempt: u32,
    series_error: Option<String>,
    series_receiver: Option<mpsc::Receiver<SeriesMessage>>,
    detail_movie: Option<Stream>,
    movie_info: Option<MovieInfo>,
    movie_loading: bool,
    movie_attempt: u32,
    movie_error: Option<String>,
    movie_receiver: Option<mpsc::Receiver<MovieMessage>>,
    mini_pinned: bool,
    mini_width: f32,
    mini_pos: Option<egui::Pos2>,
    mini_detached: bool,
    detached_state: Arc<Mutex<DetachedState>>,
    visible_limit: usize,
    fullscreen: bool,
    fullscreen_chrome: bool,
    fullscreen_channels_open: bool,
    channels_search: String,
    video_blur_texture: Option<egui::TextureHandle>,
    onboarding: bool,
    form: Form,
    add_open: bool,
    test_url: String,
    test_headers: String,
    session_headers: Vec<(String, String)>,
    session_headers_text: String,
    autoplay: Option<i64>,
    initial_series: Option<i64>,
    initial_movie: Option<i64>,
    pending_episode: Option<(i64, i32, i32)>,
    start_mini: bool,
    start_fullscreen: bool,
    start_channels: bool,
    start_detached: bool,
}

impl RustyApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        db: Database,
        autoplay: Option<i64>,
        direct: Option<(i64, String)>,
        initial_section: String,
        initial_series: Option<i64>,
        initial_movie: Option<i64>,
        start_mini: bool,
        start_fullscreen: bool,
        start_channels: bool,
        start_detached: bool,
        pending_episode: Option<(i64, i32, i32)>,
    ) -> Self {
        let mut style = (*cc.egui_ctx.style()).clone();
        style.spacing.item_spacing = Vec2::new(8.0, 8.0);
        style.spacing.button_padding = Vec2::new(12.0, 6.0);
        let mut visuals = egui::Visuals::dark();
        visuals.panel_fill = SHEET;
        visuals.window_fill = CARD;
        visuals.extreme_bg_color = SURFACE;
        visuals.faint_bg_color = SURFACE;
        visuals.widgets.inactive.bg_fill = CARD;
        visuals.widgets.hovered.bg_fill = CARD2;
        visuals.widgets.active.bg_fill = CARD2;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, CARD_BORDER);
        visuals.selection.bg_fill = Color32::from_rgb(70, 32, 24);
        visuals.selection.stroke = Stroke::new(1.0_f32, AMBER);
        style.visuals = visuals;
        cc.egui_ctx.set_style(style);

        let playlists = db.list_playlists().unwrap_or_default();
        let selected = playlists
            .iter()
            .find(|playlist| playlist.is_default)
            .or_else(|| playlists.first())
            .map(|playlist| playlist.id);
        let onboarding = playlists.is_empty();
        let mut app = Self {
            ctx: cc.egui_ctx.clone(),
            db,
            playlists,
            selected,
            catalog: None,
            section: Section::Live,
            tab: Tab::All,
            category: None,
            search: String::new(),
            grid: false,
            only_direct: false,
            settings_open: false,
            about_open: false,
            status: "Listo".into(),
            busy: false,
            receiver: None,
            play_receiver: None,
            device_id: device_id(),
            favorites: Vec::new(),
            favorites_revision: 0,
            filtered_items: Vec::new(),
            filter_key: String::new(),
            engine: EmbeddedPlayer::new(),
            paused: false,
            volume: 100.0,
            video_texture: None,
            video_generation: 0,
            player_open: false,
            play_started_at: Instant::now(),
            retry_at: None,
            retry_count: 0,
            current: None,
            current_stream: None,
            series_queue: None,
            auto_next_at: None,
            auto_next_stream: None,
            current_position: 0.0,
            current_duration: 0.0,
            pending_start: None,
            last_progress_save: Instant::now(),
            last_state_poll: Instant::now(),
            history: Vec::new(),
            detail_series: None,
            series_info: None,
            series_loading: false,
            series_attempt: 0,
            series_error: None,
            series_receiver: None,
            detail_movie: None,
            movie_info: None,
            movie_loading: false,
            movie_attempt: 0,
            movie_error: None,
            movie_receiver: None,
            mini_pinned: true,
            mini_width: 300.0,
            mini_pos: None,
            mini_detached: false,
            detached_state: Arc::new(Mutex::new(DetachedState::default())),
            visible_limit: 60,
            fullscreen: false,
            fullscreen_chrome: true,
            fullscreen_channels_open: false,
            channels_search: String::new(),
            video_blur_texture: None,
            onboarding,
            form: Form::default(),
            add_open: false,
            test_url: String::new(),
            test_headers: String::new(),
            session_headers: load_session_headers(),
            session_headers_text: std::fs::read_to_string(session_headers_path())
                .unwrap_or_default(),
            autoplay,
            initial_series,
            initial_movie,
            pending_episode,
            start_mini,
            start_fullscreen,
            start_channels,
            start_detached,
        };
        app.refresh_favorites();
        app.reload_history();
        app.section = match initial_section.as_str() {
            "movies" | "peliculas" | "películas" => Section::Movies,
            "series" => Section::Series,
            "history" | "historial" => Section::History,
            _ => Section::Live,
        };
        if let Some((id, name)) = direct {
            app.onboarding = false;
            app.catalog = Some(Catalog::default());
            let stream = Stream {
                id,
                name,
                kind: MediaType::Live,
                ..Default::default()
            };
            app.play(&stream);
        } else if !app.onboarding {
            app.start_load(false);
        }
        app
    }

    fn selected_playlist(&self) -> Option<Playlist> {
        let id = self.selected?;
        self.playlists.iter().find(|playlist| playlist.id == id).cloned()
    }

    fn refresh_favorites(&mut self) {
        self.favorites = self
            .selected
            .and_then(|id| self.db.favorite_ids(id).ok())
            .unwrap_or_default();
    }

    fn reload_playlists(&mut self) {
        self.playlists = self.db.list_playlists().unwrap_or_default();
        self.onboarding = self.playlists.is_empty();
        if self.selected.is_none() {
            self.selected = self
                .playlists
                .iter()
                .find(|playlist| playlist.is_default)
                .or_else(|| self.playlists.first())
                .map(|playlist| playlist.id);
        }
        self.refresh_favorites();
    }

    fn select_playlist(&mut self, id: i64) {
        if self.selected == Some(id) {
            return;
        }
        self.selected = Some(id);
        self.start_load(false);
    }

    fn maybe_autoplay(&mut self) {
        if let Some((series_id, season, episode)) = self.pending_episode.take() {
            let series = self.catalog.as_ref().and_then(|catalog| {
                catalog
                    .series
                    .iter()
                    .find(|series| series.id == series_id)
                    .cloned()
            });
            let name = series
                .as_ref()
                .map(|series| format!("{} T{}E{:02}", series.name, season, episode))
                .unwrap_or_else(|| format!("Serie {series_id} T{season}E{episode:02}"));
            let stream = Stream {
                id: 0,
                name,
                logo: series.as_ref().and_then(|series| series.cover.clone()),
                group: series.as_ref().map(|series| series.name.clone()),
                kind: MediaType::Series,
                series_id: Some(series_id),
                season: Some(season),
                episode: Some(episode),
                has_direct_url: false,
                ..Default::default()
            };
            self.play(&stream);
            return;
        }

        let Some(id) = self.autoplay.take() else {
            return;
        };
        let stream = self.catalog.as_ref().and_then(|catalog| {
            catalog
                .live
                .iter()
                .chain(catalog.vod.iter())
                .find(|stream| stream.id == id)
                .cloned()
        });
        if let Some(stream) = stream {
            self.play(&stream);
        }
    }

    fn apply_initial_detail(&mut self) {
        if let Some(id) = self.initial_series.take() {
            if let Some(series) = self
                .catalog
                .as_ref()
                .and_then(|catalog| catalog.series.iter().find(|series| series.id == id).cloned())
            {
                self.section = Section::Series;
                self.open_series(series);
            }
        }
        if let Some(id) = self.initial_movie.take() {
            if let Some(stream) = self
                .catalog
                .as_ref()
                .and_then(|catalog| catalog.vod.iter().find(|stream| stream.id == id).cloned())
            {
                self.section = Section::Movies;
                self.open_movie(stream);
            }
        }
    }

    fn start_load(&mut self, force: bool) {
        let Some(playlist) = self.selected_playlist() else {
            return;
        };

        // Buscamos una copia guardada. Si está vencida igual la mostramos
        // mientras se actualiza: el panel devuelve 404 intermitentes por
        // rate-limit y no queremos dejar la pantalla vacía.
        let mut stale: Option<Catalog> = None;
        if playlist.id != 0 {
            if let Ok(Some((fetched_at, payload))) = self.db.catalog_cache(playlist.id, "catalog")
            {
                if let Ok(catalog) = serde_json::from_str::<Catalog>(&payload) {
                    let stale_series = playlist.is_xtream() && catalog.series.is_empty();
                    if !stale_series {
                        let now = SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|duration| duration.as_secs() as i64)
                            .unwrap_or(0);
                        let fresh = now.saturating_sub(fetched_at) < 6 * 3600;
                        if !force && fresh {
                            self.status = format!(
                                "{} canales · {} películas · {} series (caché)",
                                catalog.live.len(),
                                catalog.vod.len(),
                                catalog.series.len()
                            );
                            self.catalog = Some(catalog);
                            self.onboarding = false;
                            self.busy = false;
                            self.category = None;
                            self.apply_initial_detail();
                            self.maybe_autoplay();
                            return;
                        }
                        stale = Some(catalog);
                    }
                }
            }
        }

        let ctx = self.ctx.clone();
        let (sender, receiver) = mpsc::channel();
        self.receiver = Some(receiver);
        self.busy = true;
        if let Some(catalog) = stale {
            self.status = format!(
                "Actualizando… {} canales (copia guardada)",
                catalog.live.len()
            );
            self.catalog = Some(catalog);
        } else {
            self.status = format!("Cargando {}…", playlist.name);
            self.catalog = None;
        }
        self.category = None;

        std::thread::spawn(move || {
            let message = match fetch_catalog(&playlist) {
                Ok(catalog) => Message::Catalog(Box::new(catalog)),
                Err(error) => Message::Error(error),
            };
            let _ = sender.send(message);
            ctx.request_repaint();
        });
    }

    fn poll(&mut self) {
        self.poll_series();
        self.poll_movie();
        let played = self
            .play_receiver
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok());
        if let Some(message) = played {
            self.play_receiver = None;
            match message {
                Message::PlayUrl {
                    title,
                    url,
                    headers,
                } => self.start_stream(&title, &url, headers),
                Message::PlayFailed => {
                    // 404 del generador: reintento silencioso, sin cerrar
                    // el reproductor ni mostrar un error al usuario.
                    if self.current_stream.is_some() {
                        self.schedule_retry();
                    }
                }
                Message::PlayError(error) => {
                    // Un episodio sin servidores no se reintenta: no tiene
                    // sentido volver a pedir el mismo enlace.
                    self.finish_playback(&error);
                }
                _ => {}
            }
            return;
        }

        let received = self
            .receiver
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok());
        let Some(message) = received else {
            return;
        };
        self.receiver = None;
        self.busy = false;
        match message {
            Message::Catalog(catalog) => {
                self.status = format!(
                    "{} canales · {} películas · {} series",
                    catalog.live.len(),
                    catalog.vod.len(),
                    catalog.series.len()
                );
                if let Some(id) = self.selected {
                    if let Ok(payload) = serde_json::to_string(&*catalog) {
                        let _ = self.db.put_catalog_cache(id, "catalog", &payload);
                    }
                }
                self.catalog = Some(*catalog);
                self.onboarding = false;
                self.apply_initial_detail();
                self.maybe_autoplay();
            }
            Message::Error(error) => {
                if self.catalog.is_some() {
                    self.status =
                        "No se pudo actualizar el catálogo; sigo con la copia guardada".into();
                } else {
                    self.status = error;
                }
            }
            Message::PlayUrl { .. } | Message::PlayFailed | Message::PlayError(_) => {}
        }
    }

    fn cancel_auto_next(&mut self) {
        self.auto_next_at = None;
        self.auto_next_stream = None;
    }

    fn play(&mut self, stream: &Stream) {
        self.cancel_auto_next();
        if stream.kind != MediaType::Series {
            self.series_queue = None;
        }
        self.retry_count = 0;
        self.retry_at = None;
        self.fullscreen_channels_open = false;
        self.mini_detached = false;
        self.player_open = true;
        self.video_texture = None;
        self.video_generation = 0;
        self.play_inner(stream, false);
    }

    /// Carga un stream en la misma instancia de libmpv. `silent` se usa para
    /// las reconexiones automáticas: no pisa el estado visible con errores.
    fn play_inner(&mut self, stream: &Stream, silent: bool) {
        self.save_current_progress();
        self.current_stream = Some(stream.clone());
        if !silent {
            self.current = Some(stream.name.clone());
        }
        self.pending_start = self.resume_position(stream);
        self.current_position = self.pending_start.unwrap_or(0.0);
        self.current_duration = 0.0;
        self.last_progress_save = Instant::now();
        self.last_state_poll = Instant::now();
        self.play_started_at = Instant::now();

        let playlist = self.selected_playlist();
        let is_xtream = playlist.as_ref().map(Playlist::is_xtream).unwrap_or(false);

        // Los episodios no salen por `/stream/gen`: ese endpoint es del vivo y
        // devuelve el promo `magma_playstore`. Magma pide `get_episode_links`
        // y resuelve el servidor externo del episodio.
        if stream.kind == MediaType::Series
            && !stream.has_direct_url
            && is_xtream
            && stream.series_id.is_some()
        {
            let playlist = playlist.expect("playlist xtream");
            let title = stream.name.clone();
            let target = stream.clone();
            let ctx = self.ctx.clone();
            let (sender, receiver) = mpsc::channel();
            self.play_receiver = Some(receiver);
            if !silent {
                self.status = "Buscando servidor del episodio…".into();
            }
            std::thread::spawn(move || {
                let message = match resolvers::resolve_series_episode(&playlist, &target) {
                    Ok(media) => Message::PlayUrl {
                        title,
                        url: media.url,
                        headers: media.headers,
                    },
                    Err(error) => {
                        Message::PlayError(format!("No pude reproducir el episodio: {error}"))
                    }
                };
                let _ = sender.send(message);
                ctx.request_repaint();
            });
            return;
        }

        // Las películas tampoco salen por `/stream/gen` (devuelve el promo o
        // `magma_expired`). El panel expone `get_vod_links` con los mismos
        // servidores externos que usan los episodios.
        if stream.kind == MediaType::Movie && !stream.has_direct_url && is_xtream {
            let playlist = playlist.expect("playlist xtream");
            let title = stream.name.clone();
            let target = stream.clone();
            let ctx = self.ctx.clone();
            let (sender, receiver) = mpsc::channel();
            self.play_receiver = Some(receiver);
            if !silent {
                self.status = "Buscando servidor de la película…".into();
            }
            std::thread::spawn(move || {
                let message = match resolvers::resolve_movie(&playlist, &target) {
                    Ok(media) => Message::PlayUrl {
                        title,
                        url: media.url,
                        headers: media.headers,
                    },
                    Err(error) => {
                        Message::PlayError(format!("No pude reproducir la película: {error}"))
                    }
                };
                let _ = sender.send(message);
                ctx.request_repaint();
            });
            return;
        }

        let needs_token = matches!(
            stream.kind,
            MediaType::Live | MediaType::Movie | MediaType::Series
        ) && !stream.has_direct_url
            && is_xtream;

        if needs_token {
            let playlist = playlist.expect("playlist xtream");
            let device = self.device_id.clone();
            let id = stream.id;
            let title = stream.name.clone();
            let mut headers = media_headers(&device);
            rusty_core::headers::merge(&mut headers, stream.headers.clone());
            let fallback = if stream.kind == MediaType::Series {
                xtream::series_url(
                    &playlist,
                    id,
                    stream.container.as_deref().unwrap_or("mp4"),
                )
            } else {
                stream.url.clone()
            };
            let ctx = self.ctx.clone();
            let (sender, receiver) = mpsc::channel();
            self.play_receiver = Some(receiver);
            if !silent {
                self.status = "Generando sesión de streaming…".into();
            }
            std::thread::spawn(move || {
                // El generador devuelve 404 intermitentes por rate-limit:
                // reintenta con espera y recién al final usa el fallback.
                let message = match resolve_live_url(&playlist, id, &device) {
                    Ok(url) => Message::PlayUrl {
                        title,
                        url,
                        headers,
                    },
                    Err(_) if !fallback.trim().is_empty() => Message::PlayUrl {
                        title,
                        url: fallback,
                        headers,
                    },
                    Err(_) => Message::PlayFailed,
                };
                let _ = sender.send(message);
                ctx.request_repaint();
            });
            return;
        }

        if let Some((url, headers)) = capture_record_for(stream.id) {
            if !silent {
                self.status = "Reproduciendo sesión capturada de la app…".into();
            }
            self.start_stream(&stream.name, &url, headers);
            return;
        }

        if stream.url.trim().is_empty() {
            self.status = "Ese ítem no trae URL de reproducción".into();
            self.current_stream = None;
            self.retry_at = None;
            return;
        }
        self.start_stream(&stream.name, &stream.url, stream.headers.clone());
    }

    fn start_stream(&mut self, title: &str, url: &str, headers: Vec<(String, String)>) {
        // Los headers específicos (captura/app) pisan a los de sesión.
        let mut merged = self.session_headers.clone();
        rusty_core::headers::merge(&mut merged, headers);
        let start_at = self.pending_start.take();
        let request = PlayRequest {
            url: url.to_string(),
            title: title.to_string(),
            headers: merged,
            start_at,
        };
        match self.engine.play(&request) {
            Ok(()) => {
                self.paused = false;
                self.current = Some(title.to_string());
                self.current_position = start_at.unwrap_or(0.0);
                self.current_duration = 0.0;
                self.last_progress_save = Instant::now();
                self.last_state_poll = Instant::now();
                if let Some(stream) = self.current_stream.clone() {
                    self.record_history_start(&stream, start_at);
                }
                self.status = match start_at {
                    Some(seconds) => format!(
                        "Reanudando {title} en {}:{:02}",
                        (seconds as u64) / 60,
                        (seconds as u64) % 60
                    ),
                    None => format!("Reproduciendo {title}"),
                };
                if self.start_mini {
                    self.start_mini = false;
                    self.player_open = false;
                }
                if self.start_detached {
                    self.start_detached = false;
                    self.mini_detached = true;
                    self.player_open = false;
                }
            }
            Err(error) => {
                self.status = error.to_string();
                self.current = None;
                self.current_stream = None;
                self.player_open = false;
            }
        }
    }

    fn schedule_retry(&mut self) {
        if self.retry_at.is_some() {
            return;
        }
        if self.retry_count >= 10 {
            self.status = "Sin señal después de varios intentos".into();
            return;
        }
        let delay = match self.retry_count {
            0 => 3,
            1 => 4,
            2 => 6,
            3 => 8,
            4 => 10,
            5 => 15,
            _ => 20,
        };
        self.retry_at = Some(Instant::now() + Duration::from_secs(delay));
        self.retry_count += 1;
        self.status = "Reconectando…".into();
    }

    fn run_pending_retry(&mut self) {
        let Some(at) = self.retry_at else {
            return;
        };
        if Instant::now() < at {
            return;
        }
        self.retry_at = None;
        let Some(stream) = self.current_stream.clone() else {
            return;
        };
        self.play_inner(&stream, true);
    }

    fn finish_playback(&mut self, status: &str) {
        self.cancel_auto_next();
        let _ = self.engine.stop();
        self.current = None;
        self.current_stream = None;
        self.current_position = 0.0;
        self.current_duration = 0.0;
        self.player_open = false;
        self.mini_detached = false;
        self.video_texture = None;
        self.video_generation = 0;
        self.retry_at = None;
        self.retry_count = 0;
        self.status = status.to_string();
    }

    fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        if let Err(error) = self.engine.pause(self.paused) {
            self.status = error.to_string();
        }
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        self.fullscreen = !self.fullscreen;
        self.fullscreen_channels_open = false;
        if self.fullscreen {
            self.fullscreen_chrome = true;
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
    }

    fn seek_to(&mut self, target: f64) {
        let target = if self.current_duration > 0.0 {
            target.clamp(0.0, (self.current_duration - 1.0).max(0.0))
        } else {
            target.max(0.0)
        };
        if let Err(error) = self.engine.seek(target) {
            self.status = error.to_string();
        } else {
            self.current_position = target;
        }
    }

    fn seek_relative(&mut self, delta: f64) {
        if !matches!(
            self.current_stream.as_ref().map(|stream| stream.kind),
            Some(MediaType::Movie) | Some(MediaType::Series)
        ) {
            return;
        }
        self.seek_to(self.current_position + delta);
    }

    /// Barra de progreso interactiva: click o arrastre para ir a ese tiempo.
    fn seek_bar(&mut self, ui: &mut Ui, width: f32) {
        let duration = self.current_duration.max(0.0);
        let fraction = if duration > 0.0 {
            (self.current_position / duration).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(width, 14.0), Sense::click_and_drag());
        let painter = ui.painter();
        let radius = egui::CornerRadius::same(7);
        painter.rect_filled(rect, radius, CARD2);

        let filled = rect.width() * fraction;
        if filled > 0.0 {
            painter.rect_filled(
                Rect::from_min_size(rect.min, Vec2::new(filled, rect.height())),
                radius,
                AMBER,
            );
        }
        let handle_x = (rect.left() + filled).clamp(rect.left() + 7.0, rect.right() - 7.0);
        painter.circle_filled(
            egui::pos2(handle_x, rect.center().y),
            7.0,
            if response.hovered() || response.dragged() {
                WHITE
            } else {
                AMBER
            },
        );

        if duration > 0.0 && (response.clicked() || response.dragged()) {
            if let Some(pointer) = response.interact_pointer_pos() {
                self.seek_to(time_at_x(rect, pointer.x, duration));
            }
        }

        if response.hovered() {
            if let Some(pointer) = response.hover_pos() {
                response.on_hover_text(fmt_time(time_at_x(rect, pointer.x, duration)));
            }
        }
    }

    fn reload_history(&mut self) {
        self.history = self
            .selected
            .and_then(|id| self.db.history(id, 80).ok())
            .unwrap_or_default();
        // Las entradas viejas de series no guardaban serie/temporada/episodio;
        // no se pueden reanudar sin adivinar. Se ocultan hasta que se vuelvan
        // a abrir desde la ficha.
        self.history
            .retain(|entry| entry.kind != "series" || entry.series_id.is_some());
    }

    fn resume_position(&self, stream: &Stream) -> Option<f64> {
        let kind = match stream.kind {
            MediaType::Movie => "movie",
            MediaType::Series => "series",
            _ => return None,
        };
        let playlist_id = self.selected?;
        let item_id = history_item_id(stream);
        let entry = self
            .db
            .history_for(playlist_id, item_id, kind)
            .ok()
            .flatten()?;
        if entry.position_ms < 30_000 {
            return None;
        }
        if entry.duration_ms > 0
            && entry.position_ms > entry.duration_ms - 30_000
        {
            return None;
        }
        Some(entry.position_ms as f64 / 1000.0)
    }

    fn record_history_start(&mut self, stream: &Stream, start_at: Option<f64>) {
        let Some(playlist_id) = self.selected else {
            return;
        };
        let kind = match stream.kind {
            MediaType::Live => "live",
            MediaType::Movie => "movie",
            MediaType::Series => "series",
            MediaType::Unspecified => "item",
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs() as i64)
            .unwrap_or(0);
        let item_id = history_item_id(stream);
        let existing = self
            .db
            .history_for(playlist_id, item_id, kind)
            .ok()
            .flatten();
        let duration_ms = if self.current_duration > 0.0 {
            (self.current_duration * 1000.0) as i64
        } else {
            existing.as_ref().map(|entry| entry.duration_ms).unwrap_or(0)
        };
        let entry = HistoryEntry {
            playlist_id,
            item_id,
            kind: kind.to_string(),
            title: stream.name.clone(),
            subtitle: stream.group.clone(),
            image: stream.logo.clone(),
            position_ms: start_at
                .map(|value| (value * 1000.0) as i64)
                .or_else(|| existing.as_ref().map(|entry| entry.position_ms))
                .unwrap_or(0),
            duration_ms,
            updated_at: now,
            series_id: stream.series_id,
            season: stream.season,
            episode: stream.episode,
        };
        let _ = self.db.save_history(&entry);
        self.reload_history();
    }

    fn save_current_progress(&mut self) {
        let Some(stream) = self.current_stream.clone() else {
            return;
        };
        let Some(playlist_id) = self.selected else {
            return;
        };
        let kind = match stream.kind {
            MediaType::Movie => "movie",
            MediaType::Series => "series",
            _ => return,
        };
        if self.current_position <= 1.0 {
            return;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|duration| duration.as_secs() as i64)
            .unwrap_or(0);
        let item_id = history_item_id(&stream);
        let existing = self
            .db
            .history_for(playlist_id, item_id, kind)
            .ok()
            .flatten();
        let duration_ms = if self.current_duration > 0.0 {
            (self.current_duration * 1000.0) as i64
        } else {
            existing.as_ref().map(|entry| entry.duration_ms).unwrap_or(0)
        };
        let entry = HistoryEntry {
            playlist_id,
            item_id,
            kind: kind.to_string(),
            title: stream.name.clone(),
            subtitle: stream.group.clone(),
            image: stream.logo.clone(),
            position_ms: (self.current_position * 1000.0) as i64,
            duration_ms,
            updated_at: now,
            series_id: stream.series_id,
            season: stream.season,
            episode: stream.episode,
        };
        let _ = self.db.save_history(&entry);
        self.reload_history();
    }

    fn play_history(&mut self, entry: &HistoryEntry) {
        let kind = match entry.kind.as_str() {
            "live" => MediaType::Live,
            "movie" => MediaType::Movie,
            _ => MediaType::Series,
        };
        let found = self.catalog.as_ref().and_then(|catalog| {
            catalog
                .live
                .iter()
                .chain(catalog.vod.iter())
                .find(|stream| stream.id == entry.item_id && stream.kind == kind)
                .cloned()
        });
        let stream = if kind == MediaType::Series {
            let Some(series_id) = entry.series_id else {
                self.status =
                    "Ese episodio viejo no guardó la serie; abrila de nuevo desde Series".into();
                return;
            };
            Stream {
                id: entry.item_id,
                name: entry.title.clone(),
                logo: entry.image.clone(),
                group: entry.subtitle.clone(),
                kind,
                has_direct_url: false,
                series_id: Some(series_id),
                season: entry.season,
                episode: entry.episode,
                ..Default::default()
            }
        } else {
            found.unwrap_or_else(|| Stream {
                id: entry.item_id,
                name: entry.title.clone(),
                logo: entry.image.clone(),
                group: entry.subtitle.clone(),
                kind,
                has_direct_url: false,
                ..Default::default()
            })
        };
        self.play(&stream);
    }

    fn open_series(&mut self, series: Series) {
        self.close_movie();
        self.detail_series = Some(series.clone());
        self.series_info = None;
        self.series_error = None;
        self.series_attempt = 0;
        self.series_loading = false;
        self.series_receiver = None;
        self.start_series_fetch(&series);
    }

    fn start_series_fetch(&mut self, series: &Series) {
        self.series_info = None;
        self.series_error = None;
        self.series_attempt = 0;
        self.series_loading = false;
        self.series_receiver = None;

        let Some(playlist) = self.selected_playlist() else {
            self.series_error = Some("No hay una lista seleccionada".into());
            return;
        };
        if !playlist.is_xtream() {
            self.series_error =
                Some("Los episodios necesitan una lista Xtream, no una M3U simple".into());
            return;
        }

        self.series_loading = true;
        let series_id = series.id;
        let ctx = self.ctx.clone();
        let (sender, receiver) = mpsc::channel();
        self.series_receiver = Some(receiver);
        std::thread::spawn(move || {
            let url = xtream::api_url(
                &playlist,
                "get_series_info",
                &[("series_id", &series_id.to_string())],
            );
            let delays = [2u64, 3, 5, 8, 12];
            let mut last = String::from("sin respuesta del panel");
            for attempt in 0..6usize {
                let _ = sender.send(SeriesMessage::Attempt {
                    attempt: (attempt + 1) as u32,
                    total: 6,
                });
                ctx.request_repaint();
                match get_json_once(&url) {
                    Ok(value) => {
                        let info = xtream::parse_series_info(&value);
                        if info.seasons.is_empty() && info.info.name.is_empty() {
                            last = "El panel devolvió una respuesta vacía".into();
                        } else {
                            let _ = sender.send(SeriesMessage::Info(Box::new(info)));
                            ctx.request_repaint();
                            return;
                        }
                    }
                    Err(error) => {
                        last = error;
                    }
                }
                if let Some(delay) = delays.get(attempt) {
                    std::thread::sleep(Duration::from_secs(*delay));
                }
            }
            let _ = sender.send(SeriesMessage::Error(last));
            ctx.request_repaint();
        });
    }

    fn poll_series(&mut self) {
        let message = self
            .series_receiver
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok());
        let Some(message) = message else {
            return;
        };
        match message {
            SeriesMessage::Attempt { attempt, total } => {
                let _ = total;
                self.series_attempt = attempt;
                self.series_loading = true;
            }
            SeriesMessage::Info(info) => {
                self.series_info = Some(*info);
                self.series_loading = false;
                self.series_receiver = None;
            }
            SeriesMessage::Error(error) => {
                self.series_error = Some(error);
                self.series_loading = false;
                self.series_receiver = None;
            }
        }
    }

    fn close_series(&mut self) {
        self.detail_series = None;
        self.series_info = None;
        self.series_error = None;
        self.series_loading = false;
        self.series_attempt = 0;
        self.series_receiver = None;
    }

    /// Siguiente episodio de la serie en curso, o el primero de la temporada
    /// siguiente si el actual era el último.
    fn next_episode_stream(&self) -> Option<Stream> {
        let queue = self.series_queue.as_ref()?;
        let current = self.current_stream.as_ref()?;
        if current.kind != MediaType::Series {
            return None;
        }
        if current.series_id != Some(queue.series.id) {
            return None;
        }
        next_episode_from_info(
            &queue.series,
            &queue.info,
            current.season?,
            current.episode?,
        )
    }

    fn play_episode(&mut self, series: &Series, season: i32, episode: &Episode) {
        let base = format!("{} T{}E{:02}", series.name, season, episode.number);
        let title = if episode.title.trim().is_empty() {
            base
        } else {
            format!("{base} · {}", episode.title.trim())
        };
        let cover = self
            .series_info
            .as_ref()
            .and_then(|info| info.info.cover.clone())
            .or_else(|| series.cover.clone());
        let stream = Stream {
            id: episode.id,
            name: title,
            logo: cover,
            group: Some(series.name.clone()),
            kind: MediaType::Series,
            container: episode.container.clone(),
            has_direct_url: false,
            series_id: Some(series.id),
            season: Some(season),
            episode: Some(episode.number),
            ..Default::default()
        };
        let queue = self.series_info.clone().map(|info| SeriesQueue {
            series: series.clone(),
            info,
        });
        self.close_series();
        self.series_queue = queue;
        self.play(&stream);
    }

    fn open_movie(&mut self, stream: Stream) {
        self.close_series();
        self.detail_movie = Some(stream.clone());
        self.movie_info = None;
        self.movie_error = None;
        self.movie_attempt = 0;
        self.movie_loading = false;
        self.movie_receiver = None;
        self.start_movie_fetch(&stream);
    }

    fn start_movie_fetch(&mut self, stream: &Stream) {
        self.movie_info = None;
        self.movie_error = None;
        self.movie_attempt = 0;
        self.movie_loading = false;
        self.movie_receiver = None;

        let Some(playlist) = self.selected_playlist() else {
            self.movie_error = Some("No hay una lista seleccionada".into());
            return;
        };
        if !playlist.is_xtream() {
            self.movie_error = Some("La ficha extendida necesita una lista Xtream".into());
            return;
        }

        self.movie_loading = true;
        let movie_id = stream.id;
        let ctx = self.ctx.clone();
        let (sender, receiver) = mpsc::channel();
        self.movie_receiver = Some(receiver);
        std::thread::spawn(move || {
            let url = xtream::api_url(
                &playlist,
                "get_vod_info",
                &[("vod_id", &movie_id.to_string())],
            );
            let delays = [2u64, 3, 5, 8, 12];
            let mut last = String::from("sin respuesta del panel");
            for attempt in 0..6usize {
                let _ = sender.send(MovieMessage::Attempt {
                    attempt: (attempt + 1) as u32,
                    total: 6,
                });
                ctx.request_repaint();
                match get_json_once(&url) {
                    Ok(value) => {
                        let info = xtream::parse_vod_info(&value);
                        let empty = info.plot.is_none()
                            && info.cast.is_none()
                            && info.director.is_none()
                            && info.genre.is_none()
                            && info.cover.is_none();
                        if empty {
                            last = "El panel devolvió una ficha vacía".into();
                        } else {
                            let _ = sender.send(MovieMessage::Info(Box::new(info)));
                            ctx.request_repaint();
                            return;
                        }
                    }
                    Err(error) => last = error,
                }
                if let Some(delay) = delays.get(attempt) {
                    std::thread::sleep(Duration::from_secs(*delay));
                }
            }
            let _ = sender.send(MovieMessage::Error(last));
            ctx.request_repaint();
        });
    }

    fn poll_movie(&mut self) {
        let message = self
            .movie_receiver
            .as_ref()
            .and_then(|receiver| receiver.try_recv().ok());
        let Some(message) = message else {
            return;
        };
        match message {
            MovieMessage::Attempt { attempt, total } => {
                let _ = total;
                self.movie_attempt = attempt;
                self.movie_loading = true;
            }
            MovieMessage::Info(info) => {
                self.movie_info = Some(*info);
                self.movie_loading = false;
                self.movie_receiver = None;
            }
            MovieMessage::Error(error) => {
                self.movie_error = Some(error);
                self.movie_loading = false;
                self.movie_receiver = None;
            }
        }
    }

    fn close_movie(&mut self) {
        self.detail_movie = None;
        self.movie_info = None;
        self.movie_error = None;
        self.movie_loading = false;
        self.movie_attempt = 0;
        self.movie_receiver = None;
    }

    fn poll_playback(&mut self) {
        if self.current_stream.is_none() || !self.engine.is_running() {
            return;
        }
        if self.last_state_poll.elapsed() < Duration::from_millis(800) {
            return;
        }
        self.last_state_poll = Instant::now();
        if let Some(position) = self.engine.position() {
            if position.is_finite() {
                self.current_position = position;
            }
        }
        if let Some(duration) = self.engine.duration() {
            if duration.is_finite() && duration > 0.0 {
                self.current_duration = duration;
            }
        }

        let idle = self.engine.is_idle();
        let kind = self.current_stream.as_ref().map(|stream| stream.kind);
        if idle {
            // Si ya hay un auto-next esperando, no reiniciar el contador en
            // cada poll (el video sigue idle hasta que arranque el próximo).
            if self.auto_next_at.is_some() {
                return;
            }
            self.save_current_progress();
            let resumable = matches!(
                kind,
                Some(MediaType::Movie) | Some(MediaType::Series)
            );
            let finished = resumable
                && self.current_duration > 0.0
                && self.current_position >= (self.current_duration - 15.0).max(0.0);
            if finished {
                if kind == Some(MediaType::Series) {
                    if let Some(next) = self.next_episode_stream() {
                        self.auto_next_stream = Some(next);
                        self.auto_next_at =
                            Some(Instant::now() + Duration::from_secs(5));
                        self.status = "Siguiente episodio en 5 s…".into();
                        self.ctx.request_repaint_after(Duration::from_secs(5));
                        return;
                    }
                    self.finish_playback("Fin de la serie");
                } else {
                    self.finish_playback("Reproducción finalizada");
                }
            } else if self.play_started_at.elapsed() >= Duration::from_secs(6) {
                // El canal se cayó, expiró el token o el 404 del panel:
                // reintentamos en silencio, sin cerrar el reproductor.
                self.schedule_retry();
            }
            return;
        }

        if self.play_started_at.elapsed() >= Duration::from_secs(15) {
            self.retry_count = 0;
        }
        if matches!(kind, Some(MediaType::Movie) | Some(MediaType::Series))
            && self.last_progress_save.elapsed() >= Duration::from_secs(5)
            && self.current_position > 1.0
        {
            self.last_progress_save = Instant::now();
            self.save_current_progress();
        }
    }

    fn poll_auto_next(&mut self) {
        let Some(at) = self.auto_next_at else {
            return;
        };
        let now = Instant::now();
        if now < at {
            let remaining = at - now;
            let seconds = remaining.as_secs().max(1);
            self.status = format!("Siguiente episodio en {seconds} s…");
            self.ctx.request_repaint_after(remaining);
            return;
        }
        self.auto_next_at = None;
        let Some(stream) = self.auto_next_stream.take() else {
            return;
        };
        self.play(&stream);
    }

    fn stop_playback(&mut self) {
        self.cancel_auto_next();
        self.save_current_progress();
        self.play_receiver = None;
        let _ = self.engine.stop();
        self.current = None;
        self.current_stream = None;
        self.current_position = 0.0;
        self.current_duration = 0.0;
        self.player_open = false;
        self.mini_detached = false;
        self.video_texture = None;
        self.video_generation = 0;
        self.retry_at = None;
        self.retry_count = 0;
        self.status = "Detenido".into();
    }

    fn toggle_favorite(&mut self, item: i64) {
        let Some(playlist_id) = self.selected else {
            return;
        };
        match self.db.toggle_favorite(playlist_id, item) {
            Ok(true) => self.favorites.push(item),
            Ok(false) => self.favorites.retain(|id| *id != item),
            Err(error) => self.status = error.to_string(),
        }
        self.favorites_revision = self.favorites_revision.wrapping_add(1);
    }

    fn is_favorite(&self, id: i64) -> bool {
        self.favorites.contains(&id)
    }

    fn save_form(&mut self) -> bool {
        let form = std::mem::take(&mut self.form);
        let result = playlist_from_form(&form);
        let playlist = match result {
            Ok(playlist) => playlist,
            Err(error) => {
                self.form = form;
                self.status = error;
                return false;
            }
        };
        match self.db.save_playlist(&playlist) {
            Ok(id) => {
                self.add_open = false;
                self.selected = Some(id);
                self.reload_playlists();
                self.start_load(true);
                true
            }
            Err(error) => {
                self.status = error.to_string();
                self.form = form;
                false
            }
        }
    }

    fn refresh_filter(&mut self) {
        let key = format!(
            "{:?}|{:?}|{:?}|{}|{}|{}",
            self.section,
            self.tab,
            self.category,
            self.search,
            self.favorites.len(),
            self.favorites_revision
        );
        if key != self.filter_key {
            self.filter_key = key;
            self.visible_limit = 60;
            self.filtered_items = self.compute_filtered();
        }
    }

    fn compute_filtered(&self) -> Vec<Stream> {
        let Some(catalog) = &self.catalog else {
            return Vec::new();
        };
        let source = match self.section {
            Section::Live => &catalog.live,
            Section::Movies => &catalog.vod,
            Section::Series | Section::History => return Vec::new(),
        };
        let needle = self.search.trim().to_lowercase();
        source
            .iter()
            .filter(|stream| {
                self.category
                    .map(|category| stream.category_id == category)
                    .unwrap_or(true)
            })
            .filter(|stream| needle.is_empty() || stream.name.to_lowercase().contains(&needle))
            .filter(|stream| self.tab == Tab::All || self.is_favorite(stream.id))
            .filter(|stream| !self.only_direct || stream.has_direct_url)
            .cloned()
            .collect()
    }

    fn categories(&self) -> &[Category] {
        let Some(catalog) = &self.catalog else {
            return &[];
        };
        match self.section {
            Section::Live => &catalog.live_categories,
            Section::Movies => &catalog.vod_categories,
            Section::Series => &catalog.series_categories,
            Section::History => &[],
        }
    }

    // -----------------------------------------------------------------------
    // Onboarding
    // -----------------------------------------------------------------------

    fn onboarding_ui(&mut self, ui: &mut Ui) {
        paint_gradient(ui.painter(), ui.max_rect(), GRADIENT_TOP, GRADIENT_BOTTOM);
        ui.add_space(32.0);
        ui.vertical_centered(|ui| {
            ui.set_max_width(580.0);
            paint_brand(ui, 62.0);
            ui.add_space(10.0);
            ui.label(RichText::new("RUSTY PLAYER").size(28.0).strong().color(WHITE));
            ui.label(
                RichText::new("TV en vivo, películas y series")
                    .size(13.0)
                    .color(Color32::from_rgb(255, 232, 210)),
            );
            ui.add_space(20.0);
            egui::Frame::new()
                .fill(CARD)
                .stroke(Stroke::new(1.0_f32, CARD_BORDER))
                .corner_radius(20)
                .inner_margin(24)
                .show(ui, |ui| {
                    ui.set_width(480.0);
                    ui.label(RichText::new("Conectá tu lista").size(21.0).strong().color(WHITE));
                    ui.label(
                        RichText::new(
                            "Cualquier M3U o Xtream. El formato get.php de Magma se detecta solo.",
                        )
                        .size(12.0)
                        .color(MUTED),
                    );
                    ui.add_space(12.0);
                    ui.checkbox(
                        &mut self.form.xtream,
                        RichText::new("Es Xtream / Smarters (host + usuario + clave)").color(MUTED),
                    );
                    ui.label(
                        RichText::new(if self.form.xtream { "Host" } else { "URL M3U" })
                            .size(11.0)
                            .color(MUTED),
                    );
                    text_input(
                        ui,
                        &mut self.form.url,
                        if self.form.xtream {
                            "http://panel.example:8080"
                        } else {
                            "http://servidor:8080/get.php?username=…&password=…"
                        },
                        false,
                    );
                    if self.form.xtream {
                        ui.add_space(4.0);
                        ui.label(RichText::new("Usuario").size(11.0).color(MUTED));
                        text_input(ui, &mut self.form.username, "", false);
                        ui.add_space(4.0);
                        ui.label(RichText::new("Contraseña").size(11.0).color(MUTED));
                        text_input(ui, &mut self.form.password, "", true);
                    }
                    ui.add_space(4.0);
                    ui.label(RichText::new("Nombre (opcional)").size(11.0).color(MUTED));
                    text_input(ui, &mut self.form.name, "Mi lista", false);
                    ui.add_space(14.0);
                    let button = egui::Button::new(
                        RichText::new("Comenzar")
                            .size(15.0)
                            .strong()
                            .color(Color32::from_rgb(22, 14, 10)),
                    )
                    .fill(AMBER)
                    .corner_radius(10)
                    .min_size(Vec2::new(0.0, 40.0));
                    if ui.add_sized([ui.available_width(), 40.0], button).clicked() {
                        self.save_form();
                    }
                    if self.status != "Listo" && !self.status.is_empty() && !self.busy {
                        ui.add_space(8.0);
                        ui.label(RichText::new(&self.status).size(11.0).color(LIVE_RED));
                    }
                    if self.busy {
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(RichText::new("Cargando catálogo…").size(11.0).color(MUTED));
                        });
                    }
                });
        });
    }

    fn sidebar(&mut self, ui: &mut Ui) {
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(38.0), Sense::hover());
            let painter = ui.painter();
            painter.rect_filled(rect, egui::CornerRadius::same(10), GRADIENT_MID);
            painter.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "R",
                FontId::proportional(20.0),
                WHITE,
            );
            ui.add_space(2.0);
            ui.vertical(|ui| {
                ui.label(RichText::new("RUSTY").size(14.0).strong().color(WHITE));
                ui.label(RichText::new("PLAYER").size(8.0).color(MUTED));
            });
        });
        ui.add_space(24.0);

        let nav = [
            ("TV en vivo", "TV", Section::Live),
            ("Películas", "P", Section::Movies),
            ("Series", "S", Section::Series),
            ("Historial", "H", Section::History),
        ];
        for (label, glyph, section) in nav {
            if nav_item(ui, label, glyph, self.section == section) {
                self.section = section;
                self.category = None;
                self.filter_key.clear();
                self.player_open = false;
            }
        }
        ui.add_space(4.0);
        if nav_item(ui, "Favoritos", "F", self.tab == Tab::Favorites) {
            self.tab = if self.tab == Tab::Favorites {
                Tab::All
            } else {
                Tab::Favorites
            };
            self.filter_key.clear();
            self.player_open = false;
        }

        ui.add_space(12.0);
        ui.separator();
        ui.add_space(6.0);
        ui.label(RichText::new("LISTA").size(9.0).strong().color(MUTED));
        let playlists = self.playlists.clone();
        let current = self
            .selected_playlist()
            .map(|playlist| playlist.name)
            .unwrap_or_else(|| "Sin lista".to_string());
        egui::ComboBox::from_id_salt("sidebar-playlist")
            .selected_text(RichText::new(current).size(12.0).color(WHITE))
            .width(180.0)
            .show_ui(ui, |ui| {
                for playlist in &playlists {
                    if ui
                        .selectable_label(self.selected == Some(playlist.id), &playlist.name)
                        .clicked()
                    {
                        self.select_playlist(playlist.id);
                    }
                }
            });
        ui.add_space(4.0);
        if let Some(playlist) = self.selected_playlist() {
            ui.label(RichText::new(playlist.host()).size(9.0).color(MUTED));
        }

        ui.with_layout(egui::Layout::bottom_up(Align::Min), |ui| {
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!("v{} · Rusty Player", env!("CARGO_PKG_VERSION")))
                    .size(9.0)
                    .color(MUTED),
            );
            ui.horizontal(|ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("Ajustes").size(12.0).color(MUTED))
                            .frame(false),
                    )
                    .clicked()
                {
                    self.settings_open = true;
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new("Acerca de").size(12.0).color(MUTED))
                            .frame(false),
                    )
                    .clicked()
                {
                    self.about_open = true;
                }
            });
            ui.add_space(4.0);
            ui.checkbox(
                &mut self.only_direct,
                RichText::new("Solo con URL directa").size(9.0).color(MUTED),
            );
            ui.add_space(8.0);
        });
    }

    fn topbar(&mut self, ui: &mut Ui) {
        let (title, subtitle) = match self.section {
            Section::Live => (
                "TV en vivo",
                format!(
                    "{} canales · guía no disponible en este panel",
                    self.catalog.as_ref().map(|c| c.live.len()).unwrap_or(0)
                ),
            ),
            Section::Movies => (
                "Películas",
                format!(
                    "{} títulos · catálogo del panel",
                    self.catalog.as_ref().map(|c| c.vod.len()).unwrap_or(0)
                ),
            ),
            Section::Series => (
                "Series",
                format!(
                    "{} series · temporadas y episodios",
                    self.catalog.as_ref().map(|c| c.series.len()).unwrap_or(0)
                ),
            ),
            Section::History => ("Historial", "Lo último que viste, con resume".to_string()),
        };

        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(title).size(23.0).strong().color(WHITE));
                ui.label(RichText::new(subtitle).size(10.0).color(MUTED));
            });
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if icon_button(ui, Icon::Settings, MUTED).clicked() {
                    self.settings_open = true;
                }
                if icon_button(ui, Icon::Reload, MUTED).clicked() {
                    self.start_load(true);
                }
                let search = egui::Frame::new()
                    .fill(SURFACE)
                    .stroke(Stroke::new(1.0_f32, CARD_BORDER))
                    .corner_radius(16)
                    .inner_margin(egui::Margin::symmetric(12, 5))
                    .show(ui, |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.search)
                                .hint_text("Buscar en TV, películas y series…")
                                .frame(false)
                                .desired_width(250.0),
                        )
                    });
                if search.inner.changed() {
                    self.filter_key.clear();
                    if !self.search.trim().is_empty() {
                        self.player_open = false;
                    }
                }
            });
        });
    }

    fn content(&mut self, ui: &mut Ui) {
        if self.catalog.is_none() && self.section != Section::History {
            ui.centered_and_justified(|ui| {
                if self.busy {
                    ui.vertical_centered(|ui| {
                        ui.spinner();
                        ui.add_space(6.0);
                        ui.label(RichText::new("Cargando catálogo…").color(MUTED));
                    });
                } else {
                    ui.label(RichText::new(&self.status).color(MUTED));
                }
            });
            return;
        }
        match self.section {
            Section::Live => self.live_content(ui),
            Section::Movies => self.movies_content(ui),
            Section::Series => self.series_content(ui),
            Section::History => self.history_content(ui),
        }
    }

    fn category_chips(&mut self, ui: &mut Ui) {
        let categories = self.categories().to_vec();
        ui.horizontal_wrapped(|ui| {
            if chip_button(ui, "Todas", self.category.is_none()).clicked() {
                self.category = None;
                self.filter_key.clear();
            }
            for category in categories {
                if chip_button(ui, &category.name, self.category == Some(category.id)).clicked() {
                    self.category = Some(category.id);
                    self.filter_key.clear();
                }
            }
        });
    }

    fn live_content(&mut self, ui: &mut Ui) {
        self.refresh_filter();
        let items = self.filtered_items.clone();
        if let Some(hero) = items
            .first()
            .cloned()
            .or_else(|| self.catalog.as_ref().and_then(|c| c.live.first().cloned()))
        {
            let meta = format!(
                "EN VIVO · {}",
                hero.group.clone().unwrap_or_else(|| "Sin categoría".into())
            );
            if hero_panel(
                ui,
                &hero.name,
                &meta,
                "Se reproduce al instante con el generador nativo de sesión.",
                hero.logo.as_deref(),
                "EN VIVO",
                "Reproducir",
            ) {
                self.play(&hero);
            }
            ui.add_space(12.0);
        }
        self.category_chips(ui);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Canales").size(18.0).strong().color(WHITE));
            ui.label(
                RichText::new(format!("{}", items.len()))
                    .size(10.0)
                    .color(MUTED),
            );
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new(if self.grid { "Lista" } else { "Grilla" })
                                .size(10.0)
                                .color(MUTED),
                        )
                        .fill(CARD)
                        .stroke(Stroke::new(1.0_f32, CARD_BORDER))
                        .corner_radius(12),
                    )
                    .clicked()
                {
                    self.grid = !self.grid;
                }
            });
        });
        if items.is_empty() {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Sin canales para este filtro").color(MUTED));
            });
            return;
        }

        let mut play: Option<i64> = None;
        let mut toggle: Option<i64> = None;
        let mut more = false;
        let shown = &items[..items.len().min(self.visible_limit)];
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.grid {
                    let cell = Vec2::new(170.0, 150.0);
                    let columns = ((ui.available_width() + 10.0) / (cell.x + 10.0))
                        .floor()
                        .max(1.0) as usize;
                    let mut index = 0;
                    while index < shown.len() {
                        ui.horizontal(|ui| {
                            for _ in 0..columns {
                                if index >= shown.len() {
                                    break;
                                }
                                let stream = &shown[index];
                                let response =
                                    grid_card(ui, stream, self.is_favorite(stream.id), cell);
                                if response.play {
                                    play = Some(stream.id);
                                }
                                if response.heart {
                                    toggle = Some(stream.id);
                                }
                                index += 1;
                            }
                        });
                    }
                } else {
                    for stream in shown {
                        let response = row_card(ui, stream, self.is_favorite(stream.id));
                        if response.play {
                            play = Some(stream.id);
                        }
                        if response.heart {
                            toggle = Some(stream.id);
                        }
                    }
                }
                if shown.len() < items.len() {
                    ui.add_space(10.0);
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(format!(
                                    "Mostrar más · {} de {}",
                                    shown.len(),
                                    items.len()
                                ))
                                .size(11.0)
                                .color(MUTED),
                            )
                            .fill(CARD)
                            .stroke(Stroke::new(1.0_f32, CARD_BORDER))
                            .corner_radius(12),
                        )
                        .clicked()
                    {
                        more = true;
                    }
                }
            });
        if more {
            self.visible_limit = (self.visible_limit + 60).min(items.len());
        }
        if let Some(id) = toggle {
            self.toggle_favorite(id);
        }
        if let Some(id) = play {
            if let Some(stream) = items.iter().find(|stream| stream.id == id).cloned() {
                self.play(&stream);
            }
        }
    }

    fn movies_content(&mut self, ui: &mut Ui) {
        self.refresh_filter();
        let items = self.filtered_items.clone();
        let progress: std::collections::HashMap<i64, f32> = self
            .history
            .iter()
            .filter(|entry| entry.kind == "movie" && entry.duration_ms > 0)
            .map(|entry| {
                (
                    entry.item_id,
                    (entry.position_ms as f32 / entry.duration_ms as f32).clamp(0.0, 1.0),
                )
            })
            .collect();
        let continue_items: Vec<HistoryEntry> = self
            .history
            .iter()
            .filter(|entry| entry.kind == "movie" && entry.position_ms > 0)
            .take(8)
            .cloned()
            .collect();
        let hero = items.first().cloned();
        let shown = &items[..items.len().min(self.visible_limit)];

        let mut hero_play: Option<Stream> = None;
        let mut resume: Option<HistoryEntry> = None;
        let mut detail: Option<Stream> = None;
        let mut toggle: Option<i64> = None;
        let mut more = false;

        // Todo el contenido va dentro del mismo ScrollArea: si el hero y
        // "Continuar viendo" quedan afuera, la grilla no tiene altura y las
        // películas de abajo no se pueden alcanzar.
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if let Some(hero) = &hero {
                    let meta = format!(
                        "{} · {} · ★ {:.1}",
                        hero.year.map(|year| year.to_string()).unwrap_or_else(|| "VOD".into()),
                        hero.group.clone().unwrap_or_else(|| "Película".into()),
                        hero.rating.unwrap_or(0.0)
                    );
                    if hero_panel(
                        ui,
                        &hero.name,
                        &meta,
                        "Póster, año y rating del catálogo. Se reanuda donde lo dejaste.",
                        hero.logo.as_deref(),
                        "DESTACADO",
                        "Reproducir",
                    ) {
                        hero_play = Some(hero.clone());
                    }
                    ui.add_space(12.0);
                }

                self.category_chips(ui);
                ui.add_space(8.0);

                if !continue_items.is_empty() {
                    ui.label(RichText::new("Continuar viendo").size(17.0).strong().color(WHITE));
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        for entry in &continue_items {
                            let stream = stream_from_history(entry);
                            let fraction = if entry.duration_ms > 0 {
                                (entry.position_ms as f32 / entry.duration_ms as f32)
                                    .clamp(0.0, 1.0)
                            } else {
                                0.0
                            };
                            let response = poster_card(
                                ui,
                                &stream,
                                self.is_favorite(stream.id),
                                fraction,
                                Vec2::new(164.0, 230.0),
                            );
                            if response.play {
                                resume = Some(entry.clone());
                            }
                        }
                    });
                    ui.add_space(10.0);
                }

                ui.horizontal(|ui| {
                    ui.label(RichText::new("Películas").size(17.0).strong().color(WHITE));
                    ui.label(RichText::new(format!("{}", items.len())).size(10.0).color(MUTED));
                });
                if items.is_empty() {
                    ui.add_space(20.0);
                    ui.label(RichText::new("Sin resultados").color(MUTED));
                    return;
                }

                let card = Vec2::new(164.0, 230.0);
                let columns = ((ui.available_width() + 16.0) / (card.x + 16.0))
                    .floor()
                    .max(1.0) as usize;
                let mut index = 0;
                while index < shown.len() {
                    ui.horizontal(|ui| {
                        for _ in 0..columns {
                            if index >= shown.len() {
                                break;
                            }
                            let stream = &shown[index];
                            let response = poster_card(
                                ui,
                                stream,
                                self.is_favorite(stream.id),
                                *progress.get(&stream.id).unwrap_or(&0.0),
                                card,
                            );
                            if response.play {
                                detail = Some(stream.clone());
                            }
                            if response.heart {
                                toggle = Some(stream.id);
                            }
                            index += 1;
                        }
                    });
                }
                if shown.len() < items.len() {
                    ui.add_space(10.0);
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(format!(
                                    "Mostrar más · {} de {}",
                                    shown.len(),
                                    items.len()
                                ))
                                .size(11.0)
                                .color(MUTED),
                            )
                            .fill(CARD)
                            .stroke(Stroke::new(1.0_f32, CARD_BORDER))
                            .corner_radius(12),
                        )
                        .clicked()
                    {
                        more = true;
                    }
                }
            });

        if more {
            self.visible_limit = (self.visible_limit + 60).min(items.len());
        }
        if let Some(id) = toggle {
            self.toggle_favorite(id);
        }
        if let Some(stream) = hero_play {
            self.play(&stream);
        }
        if let Some(entry) = resume {
            self.play_history(&entry);
        }
        if let Some(stream) = detail {
            self.open_movie(stream);
        }
    }

    fn filtered_series(&self) -> Vec<Series> {
        let Some(catalog) = &self.catalog else {
            return Vec::new();
        };
        let needle = self.search.trim().to_lowercase();
        catalog
            .series
            .iter()
            .filter(|series| {
                self.category
                    .map(|category| series.category_id == category)
                    .unwrap_or(true)
            })
            .filter(|series| {
                needle.is_empty() || series.name.to_lowercase().contains(&needle)
            })
            .cloned()
            .collect()
    }

    fn series_content(&mut self, ui: &mut Ui) {
        let series = self.filtered_series();
        if let Some(hero) = series.first().cloned() {
            let meta = hero
                .plot
                .clone()
                .unwrap_or_else(|| "Serie del catálogo".into());
            if hero_panel(
                ui,
                &hero.name,
                "SERIE · catálogo del panel",
                &meta,
                hero.cover.as_deref(),
                "NUEVA",
                "Ver detalle",
            ) {
                self.open_series(hero);
            }
            ui.add_space(12.0);
        }
        self.category_chips(ui);
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("Series").size(17.0).strong().color(WHITE));
            ui.label(RichText::new(format!("{}", series.len())).size(10.0).color(MUTED));
        });
        if series.is_empty() {
            ui.add_space(20.0);
            ui.label(RichText::new("Sin resultados").color(MUTED));
            return;
        }
        let mut detail: Option<Series> = None;
        let mut more = false;
        let shown = &series[..series.len().min(self.visible_limit)];
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let card = Vec2::new(164.0, 230.0);
                let columns = ((ui.available_width() + 16.0) / (card.x + 16.0))
                    .floor()
                    .max(1.0) as usize;
                let mut index = 0;
                while index < shown.len() {
                    ui.horizontal(|ui| {
                        for _ in 0..columns {
                            if index >= shown.len() {
                                break;
                            }
                            let item = &shown[index];
                            let stream = Stream {
                                id: item.id,
                                name: item.name.clone(),
                                logo: item.cover.clone(),
                                group: item.plot.clone(),
                                kind: MediaType::Series,
                                ..Default::default()
                            };
                            let response = poster_card(ui, &stream, false, 0.0, card);
                            if response.play {
                                detail = Some(item.clone());
                            }
                            index += 1;
                        }
                    });
                }
                if shown.len() < series.len() {
                    ui.add_space(10.0);
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(format!(
                                    "Mostrar más · {} de {}",
                                    shown.len(),
                                    series.len()
                                ))
                                .size(11.0)
                                .color(MUTED),
                            )
                            .fill(CARD)
                            .stroke(Stroke::new(1.0_f32, CARD_BORDER))
                            .corner_radius(12),
                        )
                        .clicked()
                    {
                        more = true;
                    }
                }
            });
        if more {
            self.visible_limit = (self.visible_limit + 60).min(series.len());
        }
        if let Some(item) = detail {
            self.open_series(item);
        }
    }

    fn history_content(&mut self, ui: &mut Ui) {
        self.reload_history();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Historial").size(18.0).strong().color(WHITE));
            ui.label(
                RichText::new(format!("{}", self.history.len()))
                    .size(10.0)
                    .color(MUTED),
            );
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Borrar historial").size(10.0).color(MUTED),
                        )
                        .fill(CARD)
                        .stroke(Stroke::new(1.0_f32, CARD_BORDER))
                        .corner_radius(10),
                    )
                    .clicked()
                {
                    if let Some(id) = self.selected {
                        let _ = self.db.clear_history(id);
                        self.reload_history();
                    }
                }
            });
        });
        ui.separator();
        if self.history.is_empty() {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Todavía no viste nada").size(14.0).color(MUTED));
                ui.label(
                    RichText::new("Reproducí un canal o una película y aparece acá.")
                        .size(11.0)
                        .color(MUTED),
                );
            });
            return;
        }
        let entries = self.history.clone();
        let mut play: Option<HistoryEntry> = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for entry in &entries {
                    if history_row(ui, entry) {
                        play = Some(entry.clone());
                    }
                }
            });
        if let Some(entry) = play {
            self.play_history(&entry);
        }
    }

    fn sync_video_texture(&mut self, ctx: &egui::Context, surface: Vec2) {
        if self.current.is_none() {
            return;
        }
        let ppp = ctx.pixels_per_point();
        let width = ((surface.x * ppp).round() as u32).clamp(320, 1280) & !1;
        let height = ((surface.y * ppp).round() as u32).clamp(180, 720) & !1;
        self.engine.set_surface_size(width, height);

        if self.engine.frame_generation() == self.video_generation {
            return;
        }
        let Some(frame) = self.engine.latest_frame() else {
            return;
        };
        self.video_generation = frame.generation;
        let mut pixels = Vec::with_capacity(frame.width * frame.height);
        for pixel in frame.rgb0.chunks_exact(4) {
            pixels.push(Color32::from_rgb(pixel[0], pixel[1], pixel[2]));
        }
        let image = egui::ColorImage {
            size: [frame.width, frame.height],
            pixels,
        };
        if self.fullscreen && self.fullscreen_chrome {
            let blur = blur_color_image(&image);
            if let Some(texture) = &mut self.video_blur_texture {
                texture.set(blur, egui::TextureOptions::LINEAR);
            } else {
                self.video_blur_texture = Some(ctx.load_texture(
                    "rusty-video-blur",
                    blur,
                    egui::TextureOptions::LINEAR,
                ));
            }
        }
        if let Some(texture) = &mut self.video_texture {
            texture.set(image, egui::TextureOptions::LINEAR);
        } else {
            self.video_texture = Some(ctx.load_texture(
                "rusty-video",
                image,
                egui::TextureOptions::LINEAR,
            ));
        }
    }

    fn detach_mini(&mut self, ctx: &egui::Context) {
        if self.current.is_none() {
            return;
        }
        self.mini_detached = true;
        self.player_open = false;
        self.fullscreen_channels_open = false;
        if self.fullscreen {
            self.fullscreen = false;
            self.fullscreen_chrome = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
    }

    fn update_detached_mini(&mut self, ctx: &egui::Context) {
        if !self.mini_detached {
            return;
        }
        if self.current.is_none() {
            self.mini_detached = false;
            return;
        }

        self.sync_video_texture(ctx, Vec2::new(480.0, 270.0));

        let (command, close, texture) = {
            let mut state = self.detached_state.lock().expect("detached mini");
            state.title = self.current.clone().unwrap_or_default();
            state.status = self.status.clone();
            state.is_live = self.current_stream.as_ref().map(|stream| stream.kind)
                == Some(MediaType::Live);
            state.position = self.current_position;
            state.duration = self.current_duration;
            state.texture = self.video_texture.as_ref().map(|texture| texture.id());
            let close = state.close_requested;
            state.close_requested = false;
            (state.command.take(), close, state.texture)
        };
        if close {
            self.mini_detached = false;
            return;
        }
        match command {
            Some(DetachedCommand::Expand) => {
                self.mini_detached = false;
                self.player_open = true;
                return;
            }
            Some(DetachedCommand::Stop) => {
                self.mini_detached = false;
                self.stop_playback();
                return;
            }
            None => {}
        }

        let viewport_id = egui::ViewportId::from_hash_of("rusty-mini-window");
        let shared = Arc::clone(&self.detached_state);
        let builder = egui::ViewportBuilder::default()
            .with_title("Rusty Player · mini")
            .with_inner_size([360.0, 220.0])
            .with_min_inner_size([240.0, 160.0])
            .with_resizable(true)
            .with_always_on_top();
        ctx.show_viewport_deferred(viewport_id, builder, move |ctx, _class| {
            let mut state = shared.lock().expect("detached mini");
            if ctx.input(|input| input.viewport().close_requested()) {
                state.close_requested = true;
            }
            let texture = state.texture.or(texture);
            let title = state.title.clone();
            let status = state.status.clone();
            let is_live = state.is_live;
            let position = state.position;
            let duration = state.duration;
            let mut expand = false;
            let mut stop = false;

            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(Color32::from_rgb(5, 5, 5)))
                .show(ctx, |ui| {
                    let screen = ui.max_rect();
                    let scale = (screen.width() / 16.0).min(screen.height() / 9.0);
                    let video = Rect::from_center_size(
                        screen.center(),
                        Vec2::new((scale * 16.0).max(16.0), (scale * 9.0).max(9.0)),
                    );
                    let painter = ui.painter().clone();
                    painter.rect_filled(screen, 0, Color32::BLACK);
                    if let Some(texture) = texture {
                        painter.image(
                            texture,
                            video,
                            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    } else {
                        painter.text(
                            video.center(),
                            Align2::CENTER_CENTER,
                            "Cargando…",
                            FontId::proportional(12.0),
                            MUTED,
                        );
                    }

                    let bottom = Rect::from_min_max(
                        egui::pos2(screen.left(), screen.bottom() - 42.0),
                        screen.max,
                    );
                    painter.rect_filled(bottom, 0, Color32::from_black_alpha(185));
                    ui.scope_builder(
                        UiBuilder::new()
                            .max_rect(bottom.shrink2(Vec2::new(10.0, 6.0))),
                        |ui| {
                            ui.horizontal(|ui| {
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Abrir")
                                                .size(10.0)
                                                .color(Color32::from_rgb(22, 14, 10)),
                                        )
                                        .fill(AMBER)
                                        .corner_radius(8),
                                    )
                                    .clicked()
                                {
                                    expand = true;
                                }
                                if ui
                                    .add(
                                        egui::Button::new(
                                            RichText::new("Detener")
                                                .size(9.0)
                                                .color(MUTED),
                                        )
                                        .frame(false),
                                    )
                                    .clicked()
                                {
                                    stop = true;
                                }
                                ui.label(
                                    RichText::new(truncate(&title, 22))
                                        .size(10.0)
                                        .color(WHITE),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(Align::Center),
                                    |ui| {
                                        ui.label(
                                            RichText::new(&status).size(8.5).color(MUTED),
                                        );
                                        if is_live {
                                            ui.label(
                                                RichText::new("EN VIVO")
                                                    .size(9.0)
                                                    .color(LIVE_RED),
                                            );
                                        } else if duration > 0.0 {
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} / {}",
                                                    fmt_time(position),
                                                    fmt_time(duration)
                                                ))
                                                .size(8.5)
                                                .color(MUTED),
                                            );
                                        }
                                    },
                                );
                            });
                        },
                    );
                });

            if expand {
                state.command = Some(DetachedCommand::Expand);
            }
            if stop {
                state.command = Some(DetachedCommand::Stop);
            }
            ctx.request_repaint();
        });
        ctx.request_repaint_of(viewport_id);
    }

    fn mini_player(&mut self, ctx: &egui::Context) {
        if self.player_open || self.mini_detached || self.current.is_none() {
            return;
        }

        let width = self.mini_width.clamp(200.0, 560.0);
        let height = width * 9.0 / 16.0;
        let screen = ctx.screen_rect();
        let default_pos = egui::pos2(
            screen.right() - width - 18.0,
            screen.bottom() - height - 64.0,
        );
        let mut pos = self.mini_pos.unwrap_or(default_pos);
        pos.x = pos
            .x
            .clamp(screen.left() + 6.0, (screen.right() - width - 6.0).max(screen.left() + 6.0));
        pos.y = pos.y.clamp(
            screen.top() + 6.0,
            (screen.bottom() - height - 6.0).max(screen.top() + 6.0),
        );

        self.sync_video_texture(ctx, Vec2::new(width, height));

        let texture = self.video_texture.as_ref().map(|texture| texture.id());
        let title = self.current.clone().unwrap_or_default();
        let is_live = self.current_stream.as_ref().map(|stream| stream.kind)
            == Some(MediaType::Live);
        let position = self.current_position;
        let duration = self.current_duration;
        let pinned = self.mini_pinned;

        let mut open_player = false;
        let mut stop = false;
        let mut toggle_pin = false;
        let mut new_pos: Option<egui::Pos2> = None;
        let mut new_width: Option<f32> = None;

        let order = if pinned {
            egui::Order::Foreground
        } else {
            egui::Order::Middle
        };
        egui::Area::new(egui::Id::new("rusty-mini-player"))
            .order(order)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                let (rect, response) = ui.allocate_exact_size(
                    Vec2::new(width, height),
                    Sense::click_and_drag(),
                );
                let painter = ui.painter().clone();
                painter.rect_filled(
                    rect.translate(Vec2::new(0.0, 3.0)),
                    egui::CornerRadius::same(14),
                    Color32::from_black_alpha(150),
                );
                painter.rect_filled(rect, egui::CornerRadius::same(14), Color32::from_rgb(5, 5, 5));

                if let Some(texture) = texture {
                    painter.image(
                        texture,
                        rect,
                        Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                } else {
                    painter.text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        "Cargando…",
                        FontId::proportional(12.0),
                        MUTED,
                    );
                }

                let top = Rect::from_min_size(rect.min, Vec2::new(rect.width(), 28.0));
                painter.rect_filled(
                    top,
                    egui::CornerRadius {
                        nw: 14,
                        ne: 14,
                        sw: 0,
                        se: 0,
                    },
                    Color32::from_black_alpha(165),
                );

                let pin_rect = Rect::from_min_size(
                    egui::pos2(rect.left() + 8.0, rect.top() + 6.0),
                    Vec2::new(46.0, 16.0),
                );
                let pin_response = ui.interact(
                    pin_rect,
                    egui::Id::new("mini-player-pin"),
                    Sense::click(),
                );
                painter.text(
                    pin_rect.center(),
                    Align2::CENTER_CENTER,
                    if pinned { "Fijado" } else { "Fijar" },
                    FontId::proportional(9.0),
                    if pinned { AMBER } else { MUTED },
                );

                let close_rect = Rect::from_min_size(
                    egui::pos2(rect.right() - 26.0, rect.top() + 5.0),
                    Vec2::splat(18.0),
                );
                let close_response = ui.interact(
                    close_rect,
                    egui::Id::new("mini-player-close"),
                    Sense::click(),
                );
                painter.circle_filled(
                    close_rect.center(),
                    9.0,
                    Color32::from_black_alpha(170),
                );
                painter.text(
                    close_rect.center(),
                    Align2::CENTER_CENTER,
                    "X",
                    FontId::proportional(9.5),
                    WHITE,
                );

                let title_rect = Rect::from_min_max(
                    egui::pos2(pin_rect.right() + 6.0, rect.top() + 5.0),
                    egui::pos2(close_rect.left() - 6.0, top.bottom()),
                );
                painter.text(
                    title_rect.left_center(),
                    Align2::LEFT_CENTER,
                    truncate(&title, 30),
                    FontId::proportional(10.5),
                    WHITE,
                );

                let bottom = Rect::from_min_max(
                    egui::pos2(rect.left(), rect.bottom() - 26.0),
                    rect.max,
                );
                painter.rect_filled(
                    bottom,
                    egui::CornerRadius {
                        nw: 0,
                        ne: 0,
                        sw: 14,
                        se: 14,
                    },
                    Color32::from_black_alpha(195),
                );
                let meta = if is_live {
                    "EN VIVO".to_string()
                } else if duration > 0.0 {
                    format!("{} / {}", fmt_time(position), fmt_time(duration))
                } else {
                    "VOD".to_string()
                };
                painter.text(
                    egui::pos2(rect.left() + 10.0, bottom.top() + 7.0),
                    Align2::LEFT_TOP,
                    meta,
                    FontId::proportional(9.0),
                    if is_live { LIVE_RED } else { MUTED },
                );
                if !is_live && duration > 0.0 {
                    let fraction = (position / duration).clamp(0.0, 1.0) as f32;
                    let bar = Rect::from_min_size(
                        egui::pos2(rect.left() + 1.0, rect.bottom() - 2.0),
                        Vec2::new((rect.width() - 2.0) * fraction, 2.0),
                    );
                    painter.rect_filled(bar, egui::CornerRadius::same(1), GREEN);
                }

                let resize_rect = Rect::from_min_size(
                    egui::pos2(rect.right() - 18.0, rect.bottom() - 18.0),
                    Vec2::splat(18.0),
                );
                let resize_response = ui.interact(
                    resize_rect,
                    egui::Id::new("mini-player-resize"),
                    Sense::drag(),
                );
                for step in 0..3 {
                    let offset = 4.0 + step as f32 * 4.0;
                    painter.line_segment(
                        [
                            egui::pos2(rect.right() - offset, rect.bottom() - 3.0),
                            egui::pos2(rect.right() - 3.0, rect.bottom() - offset),
                        ],
                        Stroke::new(1.0_f32, Color32::from_white_alpha(120)),
                    );
                }

                let resizing = resize_response.dragged();
                if resizing {
                    new_width = Some(
                        (width + resize_response.drag_delta().x).clamp(200.0, 560.0),
                    );
                }
                if response.dragged()
                    && !resizing
                    && !pin_response.hovered()
                    && !close_response.hovered()
                {
                    new_pos = Some(pos + response.drag_delta());
                }
                if pin_response.clicked() {
                    toggle_pin = true;
                }
                if close_response.clicked() {
                    stop = true;
                }
                if response.clicked()
                    && !pin_response.hovered()
                    && !close_response.hovered()
                    && !resize_response.hovered()
                {
                    open_player = true;
                }
                if response.hovered() {
                    painter.rect_stroke(
                        rect,
                        egui::CornerRadius::same(14),
                        Stroke::new(1.0_f32, AMBER),
                        StrokeKind::Inside,
                    );
                }
            });

        if toggle_pin {
            self.mini_pinned = !self.mini_pinned;
        }
        if let Some(position) = new_pos {
            self.mini_pos = Some(position);
        }
        if let Some(width) = new_width {
            self.mini_width = width;
        }
        if stop {
            self.stop_playback();
        } else if open_player {
            self.player_open = true;
        }
    }

    fn paint_blur_band(&self, ui: &Ui, screen: Rect, band: Rect, top: bool) {
        let painter = ui.painter();
        if let Some(blur) = &self.video_blur_texture {
            let height = (band.height() / screen.height()).clamp(0.0, 1.0);
            let uv = if top {
                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, height))
            } else {
                Rect::from_min_max(egui::pos2(0.0, 1.0 - height), egui::pos2(1.0, 1.0))
            };
            painter.image(blur.id(), band, uv, Color32::WHITE);
        }
        painter.rect_filled(band, 0, Color32::from_black_alpha(125));
    }

    fn fullscreen_channel_list(&mut self, ui: &mut Ui, screen: Rect) {
        if !self.fullscreen_channels_open {
            return;
        }
        let width = (screen.width() * 0.34).clamp(300.0, 440.0);
        let drawer = Rect::from_min_max(
            egui::pos2(screen.right() - width, screen.top() + 64.0),
            egui::pos2(screen.right(), screen.bottom() - 84.0),
        );
        let painter = ui.painter();
        if let Some(blur) = &self.video_blur_texture {
            painter.image(
                blur.id(),
                drawer,
                Rect::from_min_max(egui::pos2(0.5, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        painter.rect_filled(drawer, 0, Color32::from_black_alpha(205));
        painter.rect_stroke(
            drawer,
            0,
            Stroke::new(1.0_f32, CARD_BORDER),
            StrokeKind::Inside,
        );

        let needle = self.channels_search.trim().to_lowercase();
        let channels: Vec<Stream> = self
            .catalog
            .as_ref()
            .map(|catalog| {
                catalog
                    .live
                    .iter()
                    .filter(|stream| {
                        needle.is_empty()
                            || stream.name.to_lowercase().contains(&needle)
                            || stream
                                .group
                                .as_deref()
                                .unwrap_or("")
                                .to_lowercase()
                                .contains(&needle)
                    })
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let current_id = self.current_stream.as_ref().map(|stream| stream.id);
        let mut play: Option<Stream> = None;
        let mut close = false;

        ui.scope_builder(
            UiBuilder::new().max_rect(drawer.shrink2(Vec2::new(14.0, 10.0))),
            |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("Canales")
                            .size(16.0)
                            .strong()
                            .color(WHITE),
                    );
                    ui.with_layout(
                        egui::Layout::right_to_left(Align::Center),
                        |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("X").size(10.0).color(MUTED),
                                    )
                                    .frame(false),
                                )
                                .clicked()
                            {
                                close = true;
                            }
                            ui.label(
                                RichText::new(format!("{}", channels.len()))
                                    .size(9.0)
                                    .color(MUTED),
                            );
                        },
                    );
                });
                ui.add_space(4.0);
                ui.add(
                    egui::TextEdit::singleline(&mut self.channels_search)
                        .hint_text("Buscar canal…")
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(6.0);
                if channels.is_empty() {
                    ui.label(
                        RichText::new("Sin canales para esa búsqueda")
                            .size(11.0)
                            .color(MUTED),
                    );
                    return;
                }
                let row_height = 36.0;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show_rows(ui, row_height, channels.len(), |ui, range| {
                        for index in range {
                            let stream = &channels[index];
                            let selected = Some(stream.id) == current_id;
                            let (rect, response) = ui.allocate_exact_size(
                                Vec2::new(ui.available_width(), row_height),
                                Sense::click(),
                            );
                            let painter = ui.painter();
                            if selected {
                                painter.rect_filled(
                                    rect,
                                    egui::CornerRadius::same(8),
                                    Color32::from_rgb(66, 31, 24),
                                );
                            } else if response.hovered() {
                                painter.rect_filled(
                                    rect,
                                    egui::CornerRadius::same(8),
                                    CARD,
                                );
                            }
                            painter.text(
                                egui::pos2(rect.left() + 8.0, rect.center().y),
                                Align2::LEFT_CENTER,
                                truncate(&stream.name, 28),
                                FontId::proportional(11.5),
                                if selected { AMBER } else { WHITE },
                            );
                            if let Some(group) = &stream.group {
                                painter.text(
                                    egui::pos2(rect.right() - 8.0, rect.center().y),
                                    Align2::RIGHT_CENTER,
                                    truncate(group, 9),
                                    FontId::proportional(8.0),
                                    MUTED,
                                );
                            }
                            if response.clicked() {
                                play = Some(stream.clone());
                            }
                        }
                    });
            },
        );

        if close {
            self.fullscreen_channels_open = false;
        }
        if let Some(stream) = play {
            self.fullscreen_channels_open = false;
            self.play(&stream);
        }
    }

    fn fullscreen_player(&mut self, ui: &mut Ui) {
        let Some(stream) = self.current_stream.clone() else {
            self.player_open = false;
            return;
        };
        let is_vod = matches!(stream.kind, MediaType::Movie | MediaType::Series);
        let title = self.current.clone().unwrap_or_else(|| stream.name.clone());
        let screen = ui.max_rect();
        let scale = (screen.width() / 16.0).min(screen.height() / 9.0);
        let video_rect = Rect::from_center_size(
            screen.center(),
            Vec2::new((scale * 16.0).max(16.0), (scale * 9.0).max(9.0)),
        );
        self.sync_video_texture(ui.ctx(), video_rect.size());

        let painter = ui.painter().clone();
        painter.rect_filled(screen, 0, Color32::BLACK);
        if let Some(texture) = &self.video_texture {
            painter.image(
                texture.id(),
                video_rect,
                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            painter.text(
                screen.center(),
                Align2::CENTER_CENTER,
                "Cargando video…",
                FontId::proportional(15.0),
                MUTED,
            );
        }

        let drawer_width = (screen.width() * 0.34).clamp(300.0, 440.0);
        let drawer_rect = Rect::from_min_max(
            egui::pos2(screen.right() - drawer_width, screen.top() + 64.0),
            egui::pos2(screen.right(), screen.bottom() - 84.0),
        );
        let pointer = ui.ctx().pointer_interact_pos();
        let pointer_in_drawer = pointer
            .map(|position| drawer_rect.contains(position))
            .unwrap_or(false);
        let pointer_in_band = pointer
            .map(|position| {
                position.y < screen.top() + 64.0
                    || position.y > screen.bottom() - 84.0
            })
            .unwrap_or(false);

        let video_response = ui.interact(
            screen,
            ui.id().with("fullscreen-video"),
            Sense::click(),
        );
        if video_response.double_clicked() {
            self.toggle_fullscreen(ui.ctx());
            return;
        } else if video_response.clicked() && !pointer_in_band {
            if self.fullscreen_channels_open {
                if !pointer_in_drawer {
                    self.fullscreen_channels_open = false;
                }
            } else {
                self.fullscreen_chrome = !self.fullscreen_chrome;
                if !self.fullscreen_chrome {
                    self.fullscreen_channels_open = false;
                }
            }
        }

        if !self.fullscreen_chrome {
            return;
        }

        self.fullscreen_channel_list(ui, screen);

        let top = Rect::from_min_size(screen.min, Vec2::new(screen.width(), 64.0));
        self.paint_blur_band(ui, screen, top, true);
        ui.scope_builder(
            UiBuilder::new().max_rect(top.shrink2(Vec2::new(18.0, 10.0))),
            |ui| {
                ui.horizontal(|ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("< Volver").size(11.0).color(MUTED),
                            )
                            .fill(CARD)
                            .stroke(Stroke::new(1.0_f32, CARD_BORDER))
                            .corner_radius(12),
                        )
                        .clicked()
                    {
                        self.player_open = false;
                    }
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(&title).size(18.0).strong().color(WHITE),
                    );
                    ui.with_layout(
                        egui::Layout::right_to_left(Align::Center),
                        |ui| {
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new("Detener")
                                            .size(11.0)
                                            .color(MUTED),
                                    )
                                    .fill(CARD)
                                    .stroke(Stroke::new(1.0_f32, CARD_BORDER))
                                    .corner_radius(12),
                                )
                                .clicked()
                            {
                                self.stop_playback();
                            }
                            ui.label(
                                RichText::new(&self.status).size(10.0).color(MUTED),
                            );
                            ui.label(
                                RichText::new("Click: marco · Doble click: ventana")
                                    .size(9.0)
                                    .color(MUTED),
                            );
                        },
                    );
                });
            },
        );

        let bottom = Rect::from_min_max(
            egui::pos2(screen.left(), screen.bottom() - 84.0),
            screen.max,
        );
        self.paint_blur_band(ui, screen, bottom, false);
        ui.scope_builder(
            UiBuilder::new().max_rect(bottom.shrink2(Vec2::new(18.0, 10.0))),
            |ui| {
                self.playback_controls(ui, is_vod, true);
            },
        );
    }

    fn player_view(&mut self, ui: &mut Ui) {
        let Some(stream) = self.current_stream.clone() else {
            self.player_open = false;
            return;
        };
        let is_vod = matches!(stream.kind, MediaType::Movie | MediaType::Series);
        let title = self.current.clone().unwrap_or_else(|| stream.name.clone());

        ui.horizontal(|ui| {
            if ui
                .add(
                    egui::Button::new(RichText::new("< Volver").size(11.0).color(MUTED))
                        .fill(CARD)
                        .stroke(Stroke::new(1.0_f32, CARD_BORDER))
                        .corner_radius(12),
                )
                .clicked()
            {
                self.player_open = false;
            }
            ui.add_space(6.0);
            ui.vertical(|ui| {
                ui.label(RichText::new(&title).size(20.0).strong().color(WHITE));
                let meta = match stream.kind {
                    MediaType::Movie => format!(
                        "Película · {}",
                        stream.group.clone().unwrap_or_else(|| "VOD".into())
                    ),
                    MediaType::Series => format!(
                        "Serie · {}",
                        stream.group.clone().unwrap_or_else(|| "Serie".into())
                    ),
                    _ => "TV en vivo · reproducción embebida".to_string(),
                };
                ui.label(RichText::new(meta).size(10.0).color(MUTED));
            });
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if ui
                    .add(
                        egui::Button::new(RichText::new("Detener").size(11.0).color(MUTED))
                            .fill(CARD)
                            .stroke(Stroke::new(1.0_f32, CARD_BORDER))
                            .corner_radius(12),
                    )
                    .clicked()
                {
                    self.stop_playback();
                }
                ui.label(RichText::new(&self.status).size(10.0).color(MUTED));
            });
        });
        ui.add_space(8.0);

        let available = ui.available_size();
        let area_height = (available.y - 58.0).max(150.0);
        let (outer, _) = ui.allocate_exact_size(
            Vec2::new(available.x, area_height),
            Sense::hover(),
        );
        let painter = ui.painter().clone();
        painter.rect_filled(outer, egui::CornerRadius::same(16), Color32::from_rgb(5, 5, 5));

        let scale = (outer.width() / 16.0).min(outer.height() / 9.0);
        let video = Rect::from_center_size(
            outer.center(),
            Vec2::new((scale * 16.0).max(16.0), (scale * 9.0).max(9.0)),
        );

        // Pedimos a libmpv una superficie del tamaño real en píxeles físicos.
        // El render por software escala a ese tamaño y agrega las barras
        // negras que correspondan al aspecto del canal o película.
        self.sync_video_texture(ui.ctx(), video.size());
        let video_response = ui.interact(video, ui.id().with("video-surface"), Sense::click());
        if video_response.double_clicked() {
            self.toggle_fullscreen(ui.ctx());
        }

        if let Some(texture) = &self.video_texture {
            painter.image(
                texture.id(),
                video,
                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            painter.text(
                video.center(),
                Align2::CENTER_CENTER,
                "Cargando video…",
                FontId::proportional(14.0),
                MUTED,
            );
        }
        if let Some(at) = self.auto_next_at {
            let remaining = at
                .saturating_duration_since(Instant::now())
                .as_secs()
                .max(1);
            painter.rect_filled(
                video,
                egui::CornerRadius::same(12),
                Color32::from_black_alpha(150),
            );
            painter.text(
                video.center() - Vec2::new(0.0, 14.0),
                Align2::CENTER_CENTER,
                "Siguiente episodio",
                FontId::proportional(20.0),
                WHITE,
            );
            let next = self
                .auto_next_stream
                .as_ref()
                .map(|stream| truncate(&stream.name, 60))
                .unwrap_or_else(|| "…".to_string());
            painter.text(
                video.center() + Vec2::new(0.0, 16.0),
                Align2::CENTER_CENTER,
                format!("{next} en {remaining} s"),
                FontId::proportional(13.0),
                AMBER,
            );
        }
        painter.rect_stroke(
            video,
            egui::CornerRadius::same(12),
            Stroke::new(1.0_f32, CARD_BORDER),
            StrokeKind::Inside,
        );
        if self.retry_at.is_some() || self.status.contains("Reconectando") {
            painter.text(
                egui::pos2(video.left() + 14.0, video.bottom() - 12.0),
                Align2::LEFT_BOTTOM,
                "Reconectando…",
                FontId::proportional(11.0),
                AMBER,
            );
        } else if self.status.contains("Cargando") || self.status.contains("Generando") {
            painter.text(
                egui::pos2(video.left() + 14.0, video.bottom() - 12.0),
                Align2::LEFT_BOTTOM,
                "Abriendo señal…",
                FontId::proportional(11.0),
                AMBER,
            );
        }

        ui.add_space(6.0);
        self.playback_controls(ui, is_vod, false);
    }

    fn playback_controls(&mut self, ui: &mut Ui, is_vod: bool, show_channels: bool) {
        ui.horizontal(|ui| {
            if icon_button(ui, if self.paused { Icon::Play } else { Icon::Pause }, WHITE)
                .clicked()
            {
                self.toggle_pause();
            }
            if icon_button(ui, Icon::Stop, WHITE).clicked() {
                self.stop_playback();
            }
            if is_vod {
                if ui.small_button("-10").clicked() {
                    self.seek_relative(-10.0);
                }
                if ui.small_button("+10").clicked() {
                    self.seek_relative(10.0);
                }
                self.seek_bar(ui, 320.0);
                ui.label(
                    RichText::new(format!(
                        "{} / {}",
                        fmt_time(self.current_position),
                        fmt_time(self.current_duration)
                    ))
                    .size(10.0)
                    .color(MUTED),
                );
            } else {
                let (dot, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 3.5, LIVE_RED);
                ui.label(RichText::new("EN VIVO").size(11.0).strong().color(LIVE_RED));
                ui.label(
                    RichText::new("Sin EPG en este panel")
                        .size(10.0)
                        .color(MUTED),
                );
            }
            ui.separator();
            if icon_button(ui, Icon::Minus, WHITE).clicked() {
                self.volume = (self.volume - 5.0).clamp(0.0, 130.0);
                let _ = self.engine.set_volume(f64::from(self.volume));
            }
            ui.label(
                RichText::new(format!("{:.0}%", self.volume))
                    .size(10.0)
                    .color(MUTED),
            );
            if icon_button(ui, Icon::Plus, WHITE).clicked() {
                self.volume = (self.volume + 5.0).clamp(0.0, 130.0);
                let _ = self.engine.set_volume(f64::from(self.volume));
            }
            if icon_button(ui, Icon::MiniPlayer, WHITE)
                .on_hover_text("Mini player")
                .clicked()
            {
                self.detach_mini(ui.ctx());
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if show_channels && !is_vod {
                    let label = if self.fullscreen_channels_open {
                        "Canales ×"
                    } else {
                        "Canales"
                    };
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(label).size(10.0).color(WHITE),
                            )
                            .fill(if self.fullscreen_channels_open { CARD2 } else { CARD })
                            .stroke(Stroke::new(1.0_f32, CARD_BORDER))
                            .corner_radius(10),
                        )
                        .clicked()
                    {
                        self.fullscreen_channels_open = !self.fullscreen_channels_open;
                    }
                }
                ui.label(
                    RichText::new("Espacio: pausa · Flechas: 10 s")
                        .size(9.0)
                        .color(MUTED),
                );
            });
        });
    }

    fn bottom_bar(&mut self, ui: &mut Ui) {
        let is_vod = self
            .current_stream
            .as_ref()
            .map(|stream| matches!(stream.kind, MediaType::Movie | MediaType::Series))
            .unwrap_or(false);
        ui.horizontal(|ui| {
            if icon_button(ui, if self.paused { Icon::Play } else { Icon::Pause }, WHITE).clicked() {
                self.toggle_pause();
            }
            if icon_button(ui, Icon::Stop, WHITE).clicked() {
                self.stop_playback();
            }
            if is_vod {
                if ui.small_button("-10").clicked() {
                    self.seek_relative(-10.0);
                }
                if ui.small_button("+10").clicked() {
                    self.seek_relative(10.0);
                }
                self.seek_bar(ui, 180.0);
                ui.label(
                    RichText::new(format!(
                        "{} / {}",
                        fmt_time(self.current_position),
                        fmt_time(self.current_duration)
                    ))
                    .size(10.0)
                    .color(MUTED),
                );
            } else if self.current.is_some() {
                ui.label(RichText::new("EN VIVO").size(10.0).strong().color(LIVE_RED));
            }

            if icon_button(ui, Icon::Minus, WHITE).clicked() {
                self.volume = (self.volume - 5.0).clamp(0.0, 130.0);
                let _ = self.engine.set_volume(f64::from(self.volume));
            }
            ui.label(
                RichText::new(format!("{:.0}%", self.volume))
                    .size(10.0)
                    .color(MUTED),
            );
            if icon_button(ui, Icon::Plus, WHITE).clicked() {
                self.volume = (self.volume + 5.0).clamp(0.0, 130.0);
                let _ = self.engine.set_volume(f64::from(self.volume));
            }
            if icon_button(ui, Icon::MiniPlayer, WHITE)
                .on_hover_text("Mini player desprendido")
                .clicked()
                && self.current.is_some()
            {
                if self.mini_detached {
                    self.mini_detached = false;
                    self.player_open = true;
                } else {
                    self.detach_mini(ui.ctx());
                }
            }

            ui.separator();
            let title = self
                .current
                .clone()
                .unwrap_or_else(|| "Sin reproducción".into());
            if ui
                .add(
                    egui::Button::new(RichText::new(title).size(12.0).strong().color(WHITE))
                        .frame(false),
                )
                .clicked()
                && self.current.is_some()
            {
                self.player_open = true;
            }
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if self.player_open {
                    ui.label(RichText::new("Video embebido").size(9.0).color(AMBER));
                }
                ui.label(RichText::new(&self.status).size(10.0).color(MUTED));
            });
        });
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        let mut open = self.settings_open;
        egui::Window::new("Ajustes")
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_width(520.0)
            .show(ctx, |ui| {
                ui.label(RichText::new("Listas").size(15.0).strong().color(WHITE));
                let playlists = self.playlists.clone();
                for playlist in &playlists {
                    ui.horizontal(|ui| {
                        let selected = self.selected == Some(playlist.id);
                        if ui
                            .selectable_label(
                                selected,
                                RichText::new(&playlist.name)
                                    .color(if selected { AMBER } else { MUTED }),
                            )
                            .clicked()
                        {
                            self.select_playlist(playlist.id);
                        }
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            if ui.button("Eliminar").clicked() {
                                let _ = self.db.delete_playlist(playlist.id);
                                self.selected = None;
                                self.catalog = None;
                                self.reload_playlists();
                                self.reload_history();
                            }
                            if !playlist.is_default && ui.button("Predeterminada").clicked() {
                                let _ = self.db.set_default(playlist.id);
                                self.reload_playlists();
                            }
                        });
                    });
                }
                if ui.button("+ Agregar lista").clicked() {
                    self.form = Form::default();
                    self.add_open = true;
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Historial").size(15.0).strong().color(WHITE));
                    if ui.button("Borrar").clicked() {
                        if let Some(id) = self.selected {
                            let _ = self.db.clear_history(id);
                            self.reload_history();
                        }
                    }
                });
                ui.separator();
                ui.label(RichText::new("Headers de sesión").size(15.0).strong().color(WHITE));
                ui.label(
                    RichText::new(
                        "Solo si un panel exige headers de la app oficial. Se aplican a los streams.",
                    )
                    .size(11.0)
                    .color(MUTED),
                );
                ui.add(
                    egui::TextEdit::multiline(&mut self.session_headers_text)
                        .hint_text("X-App: di\nX-Version: 10/1.0.9\nX-Hash: …\nX-Did: …")
                        .desired_rows(3)
                        .desired_width(f32::INFINITY),
                );
                ui.horizontal(|ui| {
                    if ui.button("Guardar headers").clicked() {
                        self.session_headers =
                            rusty_core::headers::parse_header_block(&self.session_headers_text);
                        let _ = std::fs::write(
                            session_headers_path(),
                            &self.session_headers_text,
                        );
                        self.status = format!(
                            "{} headers de sesión guardados",
                            self.session_headers.len()
                        );
                    }
                    if ui.button("Importar de captura").clicked() {
                        match std::fs::read_to_string(capture_path())
                            .ok()
                            .and_then(|text| headers_from_capture(&text))
                        {
                            Some(headers) => {
                                self.session_headers = headers.clone();
                                self.session_headers_text = headers
                                    .iter()
                                    .map(|(key, value)| format!("{key}: {value}"))
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                let _ = std::fs::write(
                                    session_headers_path(),
                                    &self.session_headers_text,
                                );
                                self.status = "Headers importados de la captura".into();
                            }
                            None => {
                                self.status =
                                    "No encontré una captura con headers de streaming".into()
                            }
                        }
                    }
                    if ui.button("Última captura").clicked() {
                        match latest_capture() {
                            Some((url, headers)) => {
                                self.current_stream = None;
                                self.pending_start = None;
                                self.start_stream("Captura de la app", &url, headers);
                            }
                            None => {
                                self.status =
                                    "No encontré una captura de streaming reciente".into()
                            }
                        }
                    }
                });
                ui.separator();
                ui.label(RichText::new("Probar URL").size(15.0).strong().color(WHITE));
                text_input(
                    ui,
                    &mut self.test_url,
                    "http://…/stream/secure/…/….m3u8",
                    false,
                );
                ui.add_space(4.0);
                ui.label(RichText::new("Headers (opcional, uno por línea)").size(11.0).color(MUTED));
                ui.add(
                    egui::TextEdit::multiline(&mut self.test_headers)
                        .hint_text("User-Agent: …\nReferer: …")
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                );
                if ui.button("Reproducir URL").clicked() {
                    let url = self.test_url.trim().to_string();
                    if url.is_empty() {
                        self.status = "Pegá una URL para probar".into();
                    } else {
                        let headers = rusty_core::headers::parse_header_block(&self.test_headers);
                        self.current_stream = None;
                        self.pending_start = None;
                        self.start_stream("URL manual", &url, headers);
                    }
                }
                ui.separator();
                ui.label(RichText::new("Acerca de").size(15.0).strong().color(WHITE));
                ui.label(
                    RichText::new(
                        "Rusty Player — TV en vivo, películas y series. Sin anuncios ni telemetría.",
                    )
                    .size(11.0)
                    .color(MUTED),
                );
                if ui.button("Ver créditos y licencias").clicked() {
                    self.about_open = true;
                }
            });
        self.settings_open = open;
    }

    fn about_window(&mut self, ctx: &egui::Context) {
        let mut open = self.about_open;
        egui::Window::new("Acerca de Rusty Player")
            .open(&mut open)
            .resizable(true)
            .collapsible(false)
            .default_width(560.0)
            .max_height(640.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.heading(RichText::new("Rusty Player").color(WHITE));
                        ui.label(
                            RichText::new(format!(
                                "Versión {} · Rust + egui + libmpv",
                                env!("CARGO_PKG_VERSION")
                            ))
                            .size(11.0)
                            .color(MUTED),
                        );
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(
                                "Reproductor de listas M3U/M3U8 y paneles Xtream Codes para \
                                 Linux y Windows. Sin anuncios, telemetría ni premium.",
                            )
                            .size(12.0)
                            .color(WHITE),
                        );

                        ui.add_space(12.0);
                        ui.label(RichText::new("Créditos").size(15.0).strong().color(AMBER));
                        for line in [
                            "Rusty Player: reimplementación propia en Rust + egui.",
                            "Reproducción: libmpv / mpv (GPLv2+).",
                            "Interfaz: egui / eframe (MIT OR Apache-2.0).",
                            "Datos: SQLite / rusqlite.",
                            "Red: ureq y libcurl.",
                            "Gracias a la comunidad de Rust y a los proyectos open source.",
                        ] {
                            ui.label(RichText::new(format!("• {line}")).size(11.0).color(MUTED));
                        }

                        ui.add_space(12.0);
                        ui.label(
                            RichText::new("Compatibilidad")
                                .size(15.0)
                                .strong()
                                .color(AMBER),
                        );
                        ui.label(
                            RichText::new(
                                "Probado con el tipo de servidor M3U que usa Magma Player. \
                                 También acepta paneles Xtream Codes (player_api.php).",
                            )
                            .size(11.0)
                            .color(MUTED),
                        );
                        ui.label(
                            RichText::new(
                                "No está afiliado a Magma Player ni incluye su código, assets, \
                                 APK, datos o credenciales.",
                            )
                            .size(11.0)
                            .color(MUTED),
                        );

                        ui.add_space(12.0);
                        ui.label(RichText::new("Licencia").size(15.0).strong().color(AMBER));
                        ui.label(
                            RichText::new(
                                "El código de Rusty Player es MIT OR Apache-2.0. libmpv es \
                                 GPLv2+; si redistribuís el binario, revisá las obligaciones \
                                 de licencia correspondientes.",
                            )
                            .size(11.0)
                            .color(MUTED),
                        );

                        ui.add_space(12.0);
                        ui.hyperlink_to(
                            "Repositorio en GitHub",
                            "https://github.com/RexxColder/rusty-player",
                        );
                        ui.add_space(8.0);
                        if ui.button("Cerrar").clicked() {
                            self.about_open = false;
                        }
                    });
            });
        self.about_open = open && self.about_open;
    }

    fn add_window(&mut self, ctx: &egui::Context) {
        let mut open = self.add_open;
        egui::Window::new("Agregar lista")
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_width(500.0)
            .show(ctx, |ui| {
                ui.checkbox(
                    &mut self.form.xtream,
                    RichText::new("Xtream / Smarters (host + usuario + clave)").color(MUTED),
                );
                egui::Grid::new("form")
                    .num_columns(2)
                    .spacing([10.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(if self.form.xtream { "Host" } else { "URL M3U" });
                        text_input(
                            ui,
                            &mut self.form.url,
                            if self.form.xtream {
                                "http://panel.example:8080"
                            } else {
                                "http://servidor/lista.m3u"
                            },
                            false,
                        );
                        ui.end_row();
                        ui.label("Nombre");
                        text_input(ui, &mut self.form.name, "Mi lista", false);
                        ui.end_row();
                        if self.form.xtream {
                            ui.label("Usuario");
                            text_input(ui, &mut self.form.username, "", false);
                            ui.end_row();
                            ui.label("Contraseña");
                            text_input(ui, &mut self.form.password, "", true);
                            ui.end_row();
                        }
                        ui.label("Host de streaming");
                        text_input(
                            ui,
                            &mut self.form.stream_base,
                            "opcional: http://otro-host:8080",
                            false,
                        );
                        ui.end_row();
                    });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Guardar").clicked() {
                        self.save_form();
                    }
                    if ui.button("Cancelar").clicked() {
                        self.add_open = false;
                    }
                });
                if !self.status.is_empty() {
                    ui.label(RichText::new(&self.status).size(10.0).color(MUTED));
                }
            });
        self.add_open = open && self.add_open;
    }

    fn series_window(&mut self, ctx: &egui::Context) {
        let Some(series) = self.detail_series.clone() else {
            return;
        };
        let info = self.series_info.clone();
        let loading = self.series_loading;
        let attempt = self.series_attempt;
        let error = self.series_error.clone();
        let mut open = true;
        let mut close_requested = false;
        let mut retry_requested = false;
        let mut play_episode: Option<(i32, Episode)> = None;
        egui::Window::new("Serie")
            .open(&mut open)
            .resizable(true)
            .collapsible(false)
            .default_width(720.0)
            .max_height(660.0)
            .show(ctx, |ui| {
                let cover = info
                    .as_ref()
                    .and_then(|info| info.info.cover.clone())
                    .or_else(|| series.cover.clone());
                let plot = info
                    .as_ref()
                    .and_then(|info| info.info.plot.clone())
                    .or_else(|| series.plot.clone());
                let season_count = info.as_ref().map(|info| info.seasons.len()).unwrap_or(0);
                let episode_count = info
                    .as_ref()
                    .map(|info| {
                        info.seasons
                            .iter()
                            .map(|season| season.episodes.len())
                            .sum::<usize>()
                    })
                    .unwrap_or(0);

                ui.horizontal_top(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(Vec2::new(110.0, 158.0), Sense::hover());
                    poster_image(ui, rect, cover.as_deref(), &series.name, 10);
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.set_max_width(540.0);
                        ui.label(RichText::new(&series.name).size(23.0).strong().color(WHITE));
                        let meta = if season_count > 0 {
                            format!("Serie · {season_count} temporadas · {episode_count} episodios")
                        } else {
                            "Serie · ficha del panel".to_string()
                        };
                        ui.label(RichText::new(meta).size(10.0).color(AMBER));
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(
                                    plot.unwrap_or_else(|| "Sin sinopsis disponible.".into()),
                                )
                                .size(11.5)
                                .color(Color32::from_rgb(205, 195, 185)),
                            )
                            .wrap(),
                        );
                    });
                });

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(4.0);

                if loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new(format!(
                                "Esperá, reintentando con el panel… (intento {attempt}/6)"
                            ))
                            .size(11.5)
                            .color(AMBER),
                        );
                    });
                    ui.label(
                        RichText::new(
                            "El panel devuelve 404 por rate-limit en get_series_info. \
                             La app reintenta sola; no hace falta cerrar la ventana.",
                        )
                        .size(10.0)
                        .color(MUTED),
                    );
                } else if let Some(error) = &error {
                    ui.label(
                        RichText::new(format!(
                            "El panel no entregó los episodios después de 6 intentos: {error}"
                        ))
                        .size(11.0)
                        .color(AMBER),
                    );
                    ui.label(
                        RichText::new(
                            "Puede ser un límite de la cuenta o que este panel no exponga                              get_series_info. Probá con otra lista o reintentá.",
                        )
                        .size(9.5)
                        .color(MUTED),
                    );
                    if ui.button("Reintentar").clicked() {
                        retry_requested = true;
                    }
                }

                if let Some(info) = &info {
                    if info.seasons.is_empty() {
                        ui.label(
                            RichText::new("El panel no devolvió episodios para esta serie.")
                                .size(11.0)
                                .color(MUTED),
                        );
                    } else {
                        egui::ScrollArea::vertical()
                            .max_height(380.0)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                let first_season =
                                    info.seasons.first().map(|season| season.number);
                                for season in &info.seasons {
                                    egui::CollapsingHeader::new(format!(
                                        "Temporada {} · {} episodios",
                                        season.number,
                                        season.episodes.len()
                                    ))
                                    .id_salt(("season", series.id, season.number))
                                    .default_open(first_season == Some(season.number))
                                    .show(ui, |ui| {
                                        for episode in &season.episodes {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "E{:02}",
                                                        episode.number
                                                    ))
                                                    .size(10.0)
                                                    .strong()
                                                    .color(AMBER),
                                                );
                                                ui.label(
                                                    RichText::new(if episode.title.trim().is_empty()
                                                    {
                                                        format!("Episodio {}", episode.number)
                                                    } else {
                                                        episode.title.clone()
                                                    })
                                                    .size(12.0)
                                                    .color(WHITE),
                                                );
                                                if let Some(seconds) = episode.duration_secs {
                                                    ui.label(
                                                        RichText::new(fmt_time(seconds as f64))
                                                            .size(9.0)
                                                            .color(MUTED),
                                                    );
                                                }
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if ui
                                                            .add(
                                                                egui::Button::new(
                                                                    RichText::new("Reproducir")
                                                                        .size(10.0)
                                                                        .color(
                                                                            Color32::from_rgb(
                                                                                22, 14, 10,
                                                                            ),
                                                                        ),
                                                                )
                                                                .fill(AMBER)
                                                                .corner_radius(10),
                                                            )
                                                            .clicked()
                                                        {
                                                            play_episode = Some((
                                                                season.number,
                                                                episode.clone(),
                                                            ));
                                                        }
                                                    },
                                                );
                                            });
                                            ui.add_space(2.0);
                                        }
                                    });
                                }
                            });
                    }
                }

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui.button("Cerrar").clicked() {
                        close_requested = true;
                    }
                    if loading {
                        ui.spinner();
                    }
                });
            });
        if retry_requested {
            self.start_series_fetch(&series);
        }
        if let Some((season, episode)) = play_episode {
            self.play_episode(&series, season, &episode);
        } else if !open || close_requested {
            self.close_series();
        }
    }

    fn movie_window(&mut self, ctx: &egui::Context) {
        let Some(stream) = self.detail_movie.clone() else {
            return;
        };
        let info = self.movie_info.clone();
        let loading = self.movie_loading;
        let attempt = self.movie_attempt;
        let error = self.movie_error.clone();
        let resume = self.resume_position(&stream);
        let mut open = true;
        let mut close_requested = false;
        let mut retry_requested = false;
        let mut play_requested = false;

        egui::Window::new("Película")
            .open(&mut open)
            .resizable(true)
            .collapsible(false)
            .default_width(660.0)
            .max_height(620.0)
            .show(ctx, |ui| {
                let cover = info
                    .as_ref()
                    .and_then(|info| info.cover.clone())
                    .or_else(|| stream.logo.clone());
                ui.horizontal_top(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(Vec2::new(120.0, 175.0), Sense::hover());
                    poster_image(ui, rect, cover.as_deref(), &stream.name, 10);
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.set_max_width(480.0);
                        ui.label(RichText::new(&stream.name).size(23.0).strong().color(WHITE));
                        let mut meta = Vec::new();
                        if let Some(year) = stream.year {
                            meta.push(year.to_string());
                        }
                        if let Some(rating) = stream.rating.filter(|rating| *rating > 0.0) {
                            meta.push(format!("★ {rating:.1}"));
                        }
                        if let Some(group) = &stream.group {
                            meta.push(group.clone());
                        }
                        if let Some(info) = &info {
                            if let Some(genre) = &info.genre {
                                if !meta.iter().any(|value| value == genre) {
                                    meta.push(genre.clone());
                                }
                            }
                        }
                        if !meta.is_empty() {
                            ui.label(
                                RichText::new(meta.join(" · ")).size(10.0).color(AMBER),
                            );
                        }
                        ui.add_space(4.0);
                        let plot = info
                            .as_ref()
                            .and_then(|info| info.plot.clone())
                            .unwrap_or_else(|| {
                                if loading {
                                    "Cargando la ficha del panel…".to_string()
                                } else {
                                    "Sin descripción disponible.".to_string()
                                }
                            });
                        ui.add(
                            egui::Label::new(
                                RichText::new(plot)
                                    .size(11.5)
                                    .color(Color32::from_rgb(205, 195, 185)),
                            )
                            .wrap(),
                        );
                    });
                });

                ui.add_space(8.0);
                if loading {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(
                            RichText::new(format!(
                                "Esperá, reintentando con el panel… (intento {attempt}/6)"
                            ))
                            .size(11.0)
                            .color(AMBER),
                        );
                    });
                    ui.label(
                        RichText::new(
                            "get_vod_info devuelve 404 por rate-limit. La app reintenta sola.",
                        )
                        .size(9.5)
                        .color(MUTED),
                    );
                } else if let Some(error) = &error {
                    ui.label(
                        RichText::new(format!(
                            "El panel no entregó la ficha después de 6 intentos: {error}"
                        ))
                        .size(10.5)
                        .color(AMBER),
                    );
                    ui.label(
                        RichText::new(
                            "Puede ser un límite de la cuenta o que el panel no exponga                              get_vod_info. Probá con otra lista o reintentá.",
                        )
                        .size(9.0)
                        .color(MUTED),
                    );
                    if ui.button("Reintentar ficha").clicked() {
                        retry_requested = true;
                    }
                }

                if let Some(info) = &info {
                    let mut extra = Vec::new();
                    if let Some(director) = &info.director {
                        extra.push(format!("Dirección: {director}"));
                    }
                    if let Some(cast) = &info.cast {
                        extra.push(format!("Reparto: {cast}"));
                    }
                    if let Some(release) = &info.release_date {
                        extra.push(format!("Estreno: {release}"));
                    }
                    if let Some(duration) = &info.duration {
                        extra.push(format!("Duración: {duration}"));
                    }
                    if !extra.is_empty() {
                        ui.add_space(4.0);
                        ui.label(
                            RichText::new(extra.join("\n"))
                                .size(10.0)
                                .color(MUTED),
                        );
                    }
                }

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    let label = match resume {
                        Some(seconds) => format!("Reanudar en {}", fmt_time(seconds)),
                        None => "Reproducir".to_string(),
                    };
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new(label)
                                    .size(12.0)
                                    .strong()
                                    .color(Color32::from_rgb(22, 14, 10)),
                            )
                            .fill(AMBER)
                            .corner_radius(10)
                            .min_size(Vec2::new(130.0, 34.0)),
                        )
                        .clicked()
                    {
                        play_requested = true;
                    }
                    if ui.button("Cerrar").clicked() {
                        close_requested = true;
                    }
                });
            });

        if retry_requested {
            self.start_movie_fetch(&stream);
        }
        if play_requested {
            self.close_movie();
            self.play(&stream);
        } else if !open || close_requested {
            self.close_movie();
        }
    }
}

impl eframe::App for RustyApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll();
        self.run_pending_retry();
        self.poll_playback();
        self.poll_auto_next();

        if self.start_fullscreen && self.current.is_some() && self.player_open {
            self.start_fullscreen = false;
            self.fullscreen = true;
            self.fullscreen_chrome = true;
            self.fullscreen_channels_open = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
        }
        if self.start_channels && self.fullscreen && self.current.is_some() {
            self.start_channels = false;
            self.fullscreen_channels_open = true;
        }
        if self.fullscreen && (!self.player_open || self.current.is_none()) {
            self.fullscreen = false;
            self.fullscreen_chrome = true;
            self.fullscreen_channels_open = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }

        if self.current.is_some() && !ctx.wants_keyboard_input() {
            if ctx.input(|input| input.key_pressed(egui::Key::Space)) {
                self.toggle_pause();
            }
            if ctx.input(|input| input.key_pressed(egui::Key::ArrowLeft)) {
                self.seek_relative(-10.0);
            }
            if ctx.input(|input| input.key_pressed(egui::Key::ArrowRight)) {
                self.seek_relative(10.0);
            }
            if ctx.input(|input| input.key_pressed(egui::Key::End))
                && self.current_duration > 0.0
            {
                self.seek_relative(self.current_duration - self.current_position - 5.0);
            }
            if ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
                if self.fullscreen {
                    self.fullscreen = false;
                    self.fullscreen_chrome = true;
                    self.fullscreen_channels_open = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
                } else {
                    self.player_open = false;
                }
            }
        }

        if self.onboarding {
            egui::CentralPanel::default()
                .frame(egui::Frame::new().fill(GRADIENT_TOP))
                .show(ctx, |ui| self.onboarding_ui(ui));
            return;
        }
        let immersive = self.fullscreen && self.player_open && self.current.is_some();
        if !immersive {
            egui::SidePanel::left("sidebar")
                .resizable(false)
                .exact_width(220.0)
                .frame(
                    egui::Frame::new()
                        .fill(SIDEBAR_BG)
                        .inner_margin(egui::Margin::symmetric(14, 0)),
                )
                .show(ctx, |ui| self.sidebar(ui));

            egui::TopBottomPanel::top("topbar")
                .frame(
                    egui::Frame::new()
                        .fill(SHEET)
                        .inner_margin(egui::Margin::symmetric(24, 10)),
                )
                .show(ctx, |ui| self.topbar(ui));
        }

        if !(self.player_open && self.current.is_some()) {
            egui::TopBottomPanel::bottom("player")
                .frame(
                    egui::Frame::new()
                        .fill(DARK_BAR)
                        .inner_margin(egui::Margin::symmetric(18, 8)),
                )
                .show(ctx, |ui| self.bottom_bar(ui));
        }
        let show_player = self.player_open && self.current.is_some();
        let central_frame = if immersive {
            egui::Frame::new().fill(Color32::BLACK)
        } else {
            egui::Frame::new()
                .fill(SHEET)
                .inner_margin(egui::Margin::symmetric(24, 10))
        };
        egui::CentralPanel::default()
            .frame(central_frame)
            .show(ctx, |ui| {
                if show_player {
                    if immersive {
                        self.fullscreen_player(ui);
                    } else {
                        self.player_view(ui);
                    }
                } else {
                    self.content(ui);
                }
            });

        if self.settings_open {
            self.settings_window(ctx);
        }
        if self.about_open {
            self.about_window(ctx);
        }
        if self.add_open {
            self.add_window(ctx);
        }
        if self.detail_series.is_some() {
            self.series_window(ctx);
        }
        if self.detail_movie.is_some() {
            self.movie_window(ctx);
        }
        self.mini_player(ctx);
        self.update_detached_mini(ctx);

        let delay = if self.current.is_some() || self.series_loading || self.movie_loading || self.busy {
            33
        } else {
            120
        };
        ctx.request_repaint_after(Duration::from_millis(delay));
    }
}

// ---------------------------------------------------------------------------
// Entrada de listas
// ---------------------------------------------------------------------------

fn playlist_from_form(form: &Form) -> Result<Playlist, String> {
    if form.xtream {
        if form.username.trim().is_empty() || form.password.is_empty() {
            return Err("Xtream necesita usuario y contraseña".into());
        }
        let host = normalize_host(&form.url);
        if host.is_empty() {
            return Err("Falta el host del panel".into());
        }
        let name = display_name(&form.name, &host);
        let mut playlist = Playlist::xtream(host, name, form.username.trim(), &form.password);
        playlist.stream_base = normalize_host(&form.stream_base);
        return Ok(playlist);
    }
    playlist_from_input(&form.url, &form.name)
}

/// Acepta cualquier M3U y detecta el formato `get.php?username=&password=`
/// (el que usa Magma Player) para tratarlo como Xtream.
fn playlist_from_input(raw: &str, name: &str) -> Result<Playlist, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("Pegá la URL de tu lista M3U".into());
    }
    let with_scheme = if raw.contains("://") {
        raw.to_string()
    } else {
        format!("http://{raw}")
    };
    let url = Url::parse(&with_scheme).map_err(|error| format!("URL inválida: {error}"))?;

    let is_get_php = url
        .path_segments()
        .and_then(|mut segments| segments.next_back())
        .map(|last| last.eq_ignore_ascii_case("get.php"))
        .unwrap_or(false);

    if is_get_php {
        let mut username = None;
        let mut password = None;
        for (key, value) in url.query_pairs() {
            if key.eq_ignore_ascii_case("username") {
                username = Some(value.to_string());
            }
            if key.eq_ignore_ascii_case("password") {
                password = Some(value.to_string());
            }
        }
        if let (Some(username), Some(password)) = (username, password) {
            if !username.trim().is_empty() {
                let mut host = format!("{}://{}", url.scheme(), url.host_str().unwrap_or_default());
                if let Some(port) = url.port() {
                    host.push_str(&format!(":{port}"));
                }
                let name = display_name(name, &host);
                return Ok(Playlist::xtream(host, name, username, password));
            }
        }
    }

    let name = display_name(name, url.host_str().unwrap_or("Mi lista"));
    Ok(Playlist::new(with_scheme, name))
}

fn normalize_host(raw: &str) -> String {
    let mut host = raw.trim().to_string();
    if host.is_empty() {
        return host;
    }
    if !host.starts_with("http://") && !host.starts_with("https://") {
        host = format!("http://{host}");
    }
    while host.ends_with('/') {
        host.pop();
    }
    host
}

fn display_name(name: &str, fallback: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        fallback.trim_start_matches("http://").trim_start_matches("https://").to_string()
    } else {
        name.to_string()
    }
}

// ---------------------------------------------------------------------------
// Dibujo
// ---------------------------------------------------------------------------

fn nav_item(ui: &mut Ui, label: &str, glyph: &str, active: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 40.0),
        Sense::click(),
    );
    let painter = ui.painter().clone();
    if active {
        painter.rect_filled(rect, egui::CornerRadius::same(10), Color32::from_rgb(66, 31, 24));
        painter.rect_filled(
            Rect::from_min_size(rect.min, Vec2::new(3.0, rect.height())),
            egui::CornerRadius::same(2),
            AMBER,
        );
    } else if response.hovered() {
        painter.rect_filled(rect, egui::CornerRadius::same(10), CARD);
    }
    let icon = Rect::from_min_size(
        egui::pos2(rect.left() + 14.0, rect.top() + 10.0),
        Vec2::splat(20.0),
    );
    painter.rect_filled(
        icon,
        egui::CornerRadius::same(5),
        if active { AMBER } else { CARD2 },
    );
    painter.text(
        icon.center(),
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(9.0),
        if active {
            Color32::from_rgb(22, 14, 10)
        } else {
            MUTED
        },
    );
    painter.text(
        egui::pos2(rect.left() + 44.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::proportional(13.0),
        if active { WHITE } else { MUTED },
    );
    response.clicked()
}

fn chip_button(ui: &mut Ui, label: &str, active: bool) -> Response {
    ui.add(
        egui::Button::new(
            RichText::new(label)
                .size(11.0)
                .color(if active {
                    Color32::from_rgb(22, 14, 10)
                } else {
                    MUTED
                }),
        )
        .fill(if active { AMBER } else { CARD })
        .stroke(if active {
            Stroke::NONE
        } else {
            Stroke::new(1.0_f32, CARD_BORDER)
        })
        .corner_radius(14)
        .min_size(Vec2::new(0.0, 27.0)),
    )
}

fn blur_color_image(image: &egui::ColorImage) -> egui::ColorImage {
    let [width, height] = image.size;
    let out_width = (width / 8).max(1);
    let out_height = (height / 8).max(1);
    let mut pixels = Vec::with_capacity(out_width * out_height);
    for out_y in 0..out_height {
        for out_x in 0..out_width {
            let x0 = out_x * width / out_width;
            let x1 = (((out_x + 1) * width / out_width).max(x0 + 1)).min(width);
            let y0 = out_y * height / out_height;
            let y1 = (((out_y + 1) * height / out_height).max(y0 + 1)).min(height);
            let mut red = 0u64;
            let mut green = 0u64;
            let mut blue = 0u64;
            let mut count = 0u64;
            for y in y0..y1 {
                for x in x0..x1 {
                    let pixel = image.pixels[y * width + x];
                    red += u64::from(pixel.r());
                    green += u64::from(pixel.g());
                    blue += u64::from(pixel.b());
                    count += 1;
                }
            }
            pixels.push(Color32::from_rgb(
                (red / count) as u8,
                (green / count) as u8,
                (blue / count) as u8,
            ));
        }
    }
    let mut smoothed = pixels.clone();
    for y in 0..out_height {
        for x in 0..out_width {
            let mut red = 0u32;
            let mut green = 0u32;
            let mut blue = 0u32;
            let mut count = 0u32;
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let nx = x as i32 + dx;
                    let ny = y as i32 + dy;
                    if nx < 0 || ny < 0 || nx >= out_width as i32 || ny >= out_height as i32 {
                        continue;
                    }
                    let pixel = pixels[(ny as usize) * out_width + nx as usize];
                    red += u32::from(pixel.r());
                    green += u32::from(pixel.g());
                    blue += u32::from(pixel.b());
                    count += 1;
                }
            }
            smoothed[y * out_width + x] = Color32::from_rgb(
                (red / count) as u8,
                (green / count) as u8,
                (blue / count) as u8,
            );
        }
    }
    egui::ColorImage {
        size: [out_width, out_height],
        pixels: smoothed,
    }
}

fn poster_image(ui: &mut Ui, rect: Rect, image: Option<&str>, title: &str, corner: u8) {
    let painter = ui.painter().clone();
    painter.rect_filled(rect, egui::CornerRadius::same(corner), color_for(title));
    let initial = title.chars().next().unwrap_or('?').to_uppercase().to_string();
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        initial,
        FontId::proportional(rect.height() * 0.28),
        Color32::from_white_alpha(70),
    );
    if let Some(url) = image.filter(|url| !url.trim().is_empty()) {
        let image = egui::Image::new(url.to_string()).fit_to_exact_size(rect.size());
        ui.put(rect, image);
    }
}

fn poster_card(
    ui: &mut Ui,
    stream: &Stream,
    favorite: bool,
    progress: f32,
    size: Vec2,
) -> CardResponse {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(size.x, size.y + 48.0), Sense::click());
    let card = Rect::from_min_size(rect.min, size);
    let painter = ui.painter().clone();
    painter.rect_filled(card, egui::CornerRadius::same(12), CARD);
    painter.rect_stroke(
        card,
        egui::CornerRadius::same(12),
        Stroke::new(1.0_f32, CARD_BORDER),
        StrokeKind::Inside,
    );
    let poster = card.shrink(6.0);
    poster_image(ui, poster, stream.logo.as_deref(), &stream.name, 9);

    painter.text(
        egui::pos2(card.left() + 2.0, card.bottom() + 15.0),
        Align2::LEFT_CENTER,
        truncate(&stream.name, 22),
        FontId::proportional(12.0),
        WHITE,
    );
    let meta = match (stream.year, stream.rating) {
        (Some(year), Some(rating)) if rating > 0.0 => format!("{year} · ★ {rating:.1}"),
        (Some(year), _) => year.to_string(),
        (None, Some(rating)) if rating > 0.0 => format!("★ {rating:.1}"),
        (None, None) if stream.kind == MediaType::Series => "Serie".to_string(),
        _ => String::new(),
    };
    if !meta.is_empty() {
        painter.text(
            egui::pos2(card.left() + 2.0, card.bottom() + 31.0),
            Align2::LEFT_CENTER,
            meta,
            FontId::proportional(9.0),
            MUTED,
        );
    }
    if progress > 0.0 {
        let bar = Rect::from_min_size(
            egui::pos2(poster.left() + 4.0, poster.bottom() - 6.0),
            Vec2::new(poster.width() - 8.0, 3.0),
        );
        painter.rect_filled(bar, egui::CornerRadius::same(1), Color32::from_white_alpha(45));
        let filled = Rect::from_min_size(
            bar.min,
            Vec2::new(bar.width() * progress.clamp(0.0, 1.0), 3.0),
        );
        painter.rect_filled(filled, egui::CornerRadius::same(1), GREEN);
    }
    let heart_rect = Rect::from_center_size(
        egui::pos2(card.right() - 16.0, card.top() + 16.0),
        Vec2::splat(26.0),
    );
    let heart = ui.interact(
        heart_rect,
        ui.id().with(("poster-fav", stream.id, stream.kind.as_str())),
        Sense::click(),
    );
    paint_icon(
        &painter,
        heart_rect,
        if favorite { Icon::HeartFilled } else { Icon::Heart },
        AMBER,
        heart.hovered(),
    );
    CardResponse {
        play: response.clicked() && !heart.hovered(),
        heart: heart.clicked(),
    }
}

fn history_row(ui: &mut Ui, entry: &HistoryEntry) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), 82.0),
        Sense::click(),
    );
    let painter = ui.painter().clone();
    painter.rect_filled(rect, egui::CornerRadius::same(10), CARD);
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(10),
        Stroke::new(1.0_f32, CARD_BORDER),
        StrokeKind::Inside,
    );
    let image = Rect::from_min_size(
        egui::pos2(rect.left() + 10.0, rect.top() + 10.0),
        Vec2::new(48.0, 62.0),
    );
    poster_image(ui, image, entry.image.as_deref(), &entry.title, 7);
    painter.text(
        egui::pos2(image.right() + 12.0, rect.top() + 23.0),
        Align2::LEFT_CENTER,
        truncate(&entry.title, 60),
        FontId::proportional(13.5),
        WHITE,
    );
    let kind = match entry.kind.as_str() {
        "live" => "TV en vivo",
        "movie" => "Película",
        _ => "Serie",
    };
    painter.text(
        egui::pos2(image.right() + 12.0, rect.top() + 42.0),
        Align2::LEFT_CENTER,
        format!("{kind} · {}", entry.subtitle.clone().unwrap_or_default()),
        FontId::proportional(10.0),
        MUTED,
    );
    if entry.kind == "live" {
        painter.text(
            egui::pos2(image.right() + 12.0, rect.top() + 60.0),
            Align2::LEFT_CENTER,
            "EN VIVO",
            FontId::proportional(9.0),
            LIVE_RED,
        );
    } else if entry.duration_ms > 0 {
        let fraction = (entry.position_ms as f32 / entry.duration_ms as f32).clamp(0.0, 1.0);
        let bar = Rect::from_min_size(
            egui::pos2(image.right() + 12.0, rect.top() + 62.0),
            Vec2::new(rect.width() - 220.0, 3.0),
        );
        painter.rect_filled(bar, egui::CornerRadius::same(1), Color32::from_white_alpha(45));
        painter.rect_filled(
            Rect::from_min_size(bar.min, Vec2::new(bar.width() * fraction, 3.0)),
            egui::CornerRadius::same(1),
            GREEN,
        );
        painter.text(
            egui::pos2(rect.right() - 92.0, rect.center().y),
            Align2::RIGHT_CENTER,
            format!(
                "Reanudar {}",
                fmt_time(entry.position_ms as f64 / 1000.0)
            ),
            FontId::proportional(10.0),
            AMBER,
        );
    } else {
        painter.text(
            egui::pos2(rect.right() - 92.0, rect.center().y),
            Align2::RIGHT_CENTER,
            "Ver",
            FontId::proportional(10.0),
            AMBER,
        );
    }
    paint_icon(
        &painter,
        Rect::from_center_size(
            egui::pos2(rect.right() - 26.0, rect.center().y),
            Vec2::splat(24.0),
        ),
        Icon::Play,
        AMBER,
        false,
    );
    response.clicked()
}

/// Calcula el siguiente episodio dentro de la misma temporada o, si el actual
/// era el último, el primero de la temporada siguiente.
fn next_episode_from_info(
    series: &Series,
    info: &SeriesInfo,
    season_number: i32,
    episode_number: i32,
) -> Option<Stream> {
    let cover = info.info.cover.clone().or_else(|| series.cover.clone());
    let build = |season: &rusty_core::model::Season, episode: &Episode| {
        let base = format!(
            "{} T{}E{:02}",
            series.name, season.number, episode.number
        );
        let title = if episode.title.trim().is_empty() {
            base
        } else {
            format!("{base} · {}", episode.title.trim())
        };
        Stream {
            id: episode.id,
            name: title,
            logo: cover.clone(),
            group: Some(series.name.clone()),
            kind: MediaType::Series,
            container: episode.container.clone(),
            has_direct_url: false,
            series_id: Some(series.id),
            season: Some(season.number),
            episode: Some(episode.number),
            ..Default::default()
        }
    };

    if let Some(season) = info.seasons.iter().find(|s| s.number == season_number) {
        let index = season
            .episodes
            .iter()
            .position(|episode| episode.number == episode_number)?;
        if let Some(next) = season.episodes.get(index + 1) {
            return Some(build(season, next));
        }
    }

    let next_season = info
        .seasons
        .iter()
        .find(|season| season.number > season_number && !season.episodes.is_empty())?;
    Some(build(next_season, next_season.episodes.first()?))
}

/// Clave estable para el historial. Los paneles Xtream reutilizan el mismo
/// `id` de episodio en todas las series (por ejemplo, el E01 suele ser 11),
/// así que para series se arma una clave con serie + temporada + episodio.
fn history_item_id(stream: &Stream) -> i64 {
    if stream.kind == MediaType::Series {
        if let (Some(series_id), Some(season), Some(episode)) =
            (stream.series_id, stream.season, stream.episode)
        {
            return series_id
                .saturating_mul(100_000_000)
                .saturating_add(i64::from(season.max(0)) * 100_000)
                .saturating_add(i64::from(episode.max(0)));
        }
    }
    stream.id
}

fn stream_from_history(entry: &HistoryEntry) -> Stream {
    let kind = match entry.kind.as_str() {
        "live" => MediaType::Live,
        "series" => MediaType::Series,
        _ => MediaType::Movie,
    };
    Stream {
        id: entry.item_id,
        name: entry.title.clone(),
        logo: entry.image.clone(),
        group: entry.subtitle.clone(),
        kind,
        has_direct_url: false,
        series_id: entry.series_id,
        season: entry.season,
        episode: entry.episode,
        ..Default::default()
    }
}

/// Convierte la posición X del click/drag en un tiempo de reproducción.
fn time_at_x(rect: Rect, x: f32, duration: f64) -> f64 {
    if duration <= 0.0 || rect.width() <= 0.0 {
        return 0.0;
    }
    let fraction = ((x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64;
    fraction * duration
}

fn fmt_time(seconds: f64) -> String {
    let seconds = seconds.max(0.0) as u64;
    format!("{:02}:{:02}", seconds / 60, seconds % 60)
}

fn hero_panel(
    ui: &mut Ui,
    title: &str,
    meta: &str,
    description: &str,
    image: Option<&str>,
    badge: &str,
    action: &str,
) -> bool {
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 200.0), Sense::hover());
    let painter = ui.painter().clone();
    paint_gradient(
        &painter,
        rect,
        Color32::from_rgb(60, 26, 20),
        HERO_DARK,
    );
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(18),
        Stroke::new(1.0_f32, CARD_BORDER),
        StrokeKind::Inside,
    );

    let mut clicked = false;
    ui.scope_builder(
        UiBuilder::new().max_rect(rect.shrink2(Vec2::new(24.0, 18.0))),
        |ui| {
            ui.set_max_width(620.0);
            ui.label(RichText::new(badge).size(9.0).strong().color(WHITE));
            ui.add_space(2.0);
            ui.label(RichText::new(title).size(28.0).strong().color(WHITE));
            ui.label(RichText::new(meta).size(10.0).color(MUTED));
            ui.label(RichText::new(description).size(11.5).color(Color32::from_rgb(210, 200, 190)));
            ui.add_space(8.0);
            let button = egui::Button::new(
                RichText::new(action)
                    .size(12.0)
                    .strong()
                    .color(Color32::from_rgb(22, 14, 10)),
            )
            .fill(AMBER)
            .corner_radius(9)
            .min_size(Vec2::new(120.0, 32.0));
            if ui.add(button).clicked() {
                clicked = true;
            }
        },
    );
    let image_rect = Rect::from_min_size(
        egui::pos2(rect.right() - 170.0, rect.top() + 18.0),
        Vec2::new(136.0, 164.0),
    );
    poster_image(ui, image_rect, image, title, 10);
    clicked
}

struct CardResponse {
    play: bool,
    heart: bool,
}

fn paint_gradient(painter: &egui::Painter, rect: Rect, top: Color32, bottom: Color32) {
    // Tres paradas (arriba → medio → abajo) en dos quads, sin bandas visibles.
    let mid_color = lerp_color(top, bottom, 0.55);
    let mid_y = rect.top() + rect.height() * 0.58;
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(egui::pos2(rect.left(), mid_y), mid_color);
    mesh.colored_vertex(egui::pos2(rect.right(), mid_y), mid_color);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(2, 1, 3);
    mesh.add_triangle(2, 3, 4);
    mesh.add_triangle(4, 3, 5);
    painter.add(egui::Shape::mesh(mesh));
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgba_unmultiplied(
        mix(a.r(), b.r()),
        mix(a.g(), b.g()),
        mix(a.b(), b.b()),
        255,
    )
}

fn paint_brand(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter().clone();
    painter.circle_filled(rect.center(), size * 0.5, Color32::from_white_alpha(230));
    painter.text(
        rect.center() - Vec2::new(0.0, 1.0),
        Align2::CENTER_CENTER,
        "R",
        FontId::proportional(size * 0.52),
        GRADIENT_TOP,
    );
}

fn icon_button(ui: &mut Ui, icon: Icon, tint: Color32) -> Response {
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(32.0), Sense::click());
    paint_icon(ui.painter(), rect, icon, tint, response.hovered());
    response
}

fn paint_icon(painter: &egui::Painter, rect: Rect, icon: Icon, tint: Color32, hovered: bool) {
    if hovered {
        painter.rect_filled(
            rect.shrink(4.0),
            egui::CornerRadius::same(9),
            Color32::from_white_alpha(38),
        );
    }
    let c = rect.center();
    let r = rect.width().min(rect.height()) * 0.28;
    let stroke = Stroke::new(1.8_f32, tint);

    match icon {
        Icon::Menu => {
            for offset in [-r * 0.7, 0.0, r * 0.7] {
                painter.line_segment(
                    [egui::pos2(c.x - r, c.y + offset), egui::pos2(c.x + r, c.y + offset)],
                    stroke,
                );
            }
        }
        Icon::Search => {
            painter.circle_stroke(egui::pos2(c.x - r * 0.2, c.y - r * 0.2), r * 0.65, stroke);
            painter.line_segment(
                [
                    egui::pos2(c.x + r * 0.28, c.y + r * 0.28),
                    egui::pos2(c.x + r * 0.95, c.y + r * 0.95),
                ],
                stroke,
            );
        }
        Icon::Grid => {
            let d = r * 0.55;
            for (dx, dy) in [(-d, -d), (d, -d), (-d, d), (d, d)] {
                painter.rect_filled(
                    Rect::from_center_size(egui::pos2(c.x + dx, c.y + dy), Vec2::splat(r * 0.62)),
                    egui::CornerRadius::same(2),
                    tint,
                );
            }
        }
        Icon::List => {
            for offset in [-r * 0.6, 0.0, r * 0.6] {
                painter.circle_filled(egui::pos2(c.x - r * 0.8, c.y + offset), 1.6, tint);
                painter.line_segment(
                    [egui::pos2(c.x - r * 0.3, c.y + offset), egui::pos2(c.x + r * 0.9, c.y + offset)],
                    stroke,
                );
            }
        }
        Icon::Reload => {
            painter.circle_stroke(c, r * 0.8, Stroke::new(1.8_f32, tint));
            painter.rect_filled(
                Rect::from_center_size(egui::pos2(c.x + r * 0.8, c.y - r * 0.55), Vec2::new(r * 0.5, r * 0.5)),
                egui::CornerRadius::same(1),
                tint,
            );
        }
        Icon::Settings => {
            painter.circle_stroke(c, r * 0.55, stroke);
            painter.circle_filled(c, r * 0.16, tint);
            for step in 0..8 {
                let angle = step as f32 * std::f32::consts::TAU / 8.0;
                let inner = egui::pos2(c.x + angle.cos() * r * 0.75, c.y + angle.sin() * r * 0.75);
                let outer = egui::pos2(c.x + angle.cos() * r * 1.05, c.y + angle.sin() * r * 1.05);
                painter.line_segment([inner, outer], stroke);
            }
        }
        Icon::Heart | Icon::HeartFilled => {
            let filled = matches!(icon, Icon::HeartFilled);
            let color = if filled { tint } else { tint };
            let radius = r * 0.42;
            let left = egui::pos2(c.x - radius * 0.9, c.y - radius * 0.35);
            let right = egui::pos2(c.x + radius * 0.9, c.y - radius * 0.35);
            if filled {
                painter.circle_filled(left, radius, color);
                painter.circle_filled(right, radius, color);
                painter.add(egui::Shape::convex_polygon(
                    vec![
                        egui::pos2(c.x - radius * 1.8, c.y - radius * 0.15),
                        egui::pos2(c.x + radius * 1.8, c.y - radius * 0.15),
                        egui::pos2(c.x, c.y + radius * 1.9),
                    ],
                    color,
                    Stroke::NONE,
                ));
            } else {
                // Corazón paramétrico en polilínea (el relleno no hace falta).
                let mut points = Vec::with_capacity(49);
                let scale = radius * 0.085;
                for step in 0..=48 {
                    let t = step as f32 / 48.0 * std::f32::consts::TAU;
                    let x = 16.0 * t.sin().powi(3);
                    let y = 13.0 * t.cos()
                        - 5.0 * (2.0 * t).cos()
                        - 2.0 * (3.0 * t).cos()
                        - (4.0 * t).cos();
                    points.push(egui::pos2(c.x + x * scale, c.y - y * scale));
                }
                painter.add(egui::Shape::line(points, stroke));
            }
        }
        Icon::Play => {
            painter.add(egui::Shape::convex_polygon(
                vec![
                    egui::pos2(c.x - r * 0.55, c.y - r * 0.8),
                    egui::pos2(c.x - r * 0.55, c.y + r * 0.8),
                    egui::pos2(c.x + r * 0.85, c.y),
                ],
                tint,
                Stroke::NONE,
            ));
        }
        Icon::Pause => {
            for dx in [-r * 0.4, r * 0.4] {
                painter.rect_filled(
                    Rect::from_center_size(egui::pos2(c.x + dx, c.y), Vec2::new(r * 0.38, r * 1.6)),
                    egui::CornerRadius::same(1),
                    tint,
                );
            }
        }
        Icon::Stop => {
            painter.rect_filled(
                Rect::from_center_size(c, Vec2::splat(r * 1.3)),
                egui::CornerRadius::same(2),
                tint,
            );
        }
        Icon::Minus => {
            painter.line_segment(
                [egui::pos2(c.x - r * 0.8, c.y), egui::pos2(c.x + r * 0.8, c.y)],
                Stroke::new(2.0_f32, tint),
            );
        }
        Icon::Plus => {
            painter.line_segment(
                [egui::pos2(c.x - r * 0.8, c.y), egui::pos2(c.x + r * 0.8, c.y)],
                Stroke::new(2.0_f32, tint),
            );
            painter.line_segment(
                [egui::pos2(c.x, c.y - r * 0.8), egui::pos2(c.x, c.y + r * 0.8)],
                Stroke::new(2.0_f32, tint),
            );
        }
        Icon::MiniPlayer => {
            let outer = Rect::from_center_size(c, Vec2::new(r * 2.0, r * 1.5));
            painter.rect_stroke(
                outer,
                egui::CornerRadius::same(3),
                stroke,
                StrokeKind::Inside,
            );
            painter.rect_filled(
                Rect::from_min_size(
                    egui::pos2(outer.left() + r * 0.85, outer.top() + r * 0.55),
                    Vec2::new(r * 0.95, r * 0.7),
                ),
                egui::CornerRadius::same(1),
                tint,
            );
        }
    }
}

fn row_card(ui: &mut Ui, stream: &Stream, favorite: bool) -> CardResponse {
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 74.0), Sense::click());
    let painter = ui.painter().clone();

    painter.rect_filled(rect, egui::CornerRadius::same(14), CARD);
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(14),
        Stroke::new(1.0_f32, CARD_BORDER),
        StrokeKind::Inside,
    );

    let logo_rect = Rect::from_min_size(
        egui::pos2(rect.left() + 12.0, rect.top() + 12.0),
        Vec2::splat(50.0),
    );
    logo(ui, logo_rect, stream, 12);

    let text_left = logo_rect.right() + 12.0;
    let text_width = (rect.right() - 52.0 - text_left).max(40.0);
    let name_pos = egui::pos2(text_left, rect.top() + 20.0);
    painter.text(
        name_pos,
        Align2::LEFT_CENTER,
        truncate(&stream.name, 46),
        FontId::proportional(15.0),
        RUST,
    );
    let subtitle = stream
        .group
        .clone()
        .unwrap_or_else(|| match stream.kind {
            MediaType::Live => "En vivo".into(),
            MediaType::Movie => "Película".into(),
            MediaType::Series => "Serie".into(),
            MediaType::Unspecified => String::new(),
        });
    painter.text(
        egui::pos2(text_left, rect.top() + 44.0),
        Align2::LEFT_CENTER,
        truncate(&subtitle, 54),
        FontId::proportional(12.0),
        MUTED,
    );

    let heart_rect = Rect::from_center_size(
        egui::pos2(rect.right() - 28.0, rect.center().y),
        Vec2::splat(34.0),
    );
    let heart = ui.interact(
        heart_rect,
        ui.id().with(("fav", stream.id)),
        Sense::click(),
    );
    paint_icon(
        &painter,
        heart_rect,
        if favorite { Icon::HeartFilled } else { Icon::Heart },
        AMBER,
        heart.hovered(),
    );

    let _ = text_width;
    CardResponse {
        play: response.clicked() && !heart.hovered(),
        heart: heart.clicked(),
    }
}

fn grid_card(ui: &mut Ui, stream: &Stream, favorite: bool, cell: Vec2) -> CardResponse {
    let (rect, response) = ui.allocate_exact_size(cell, Sense::click());
    let painter = ui.painter().clone();
    painter.rect_filled(rect, egui::CornerRadius::same(14), CARD);
    painter.rect_stroke(
        rect,
        egui::CornerRadius::same(14),
        Stroke::new(1.0_f32, CARD_BORDER),
        StrokeKind::Inside,
    );

    let logo_rect = Rect::from_center_size(
        egui::pos2(rect.center().x, rect.top() + 52.0),
        Vec2::new(cell.x - 34.0, 70.0),
    );
    logo(ui, logo_rect, stream, 10);

    painter.text(
        egui::pos2(rect.center().x, rect.bottom() - 38.0),
        Align2::CENTER_CENTER,
        truncate(&stream.name, 22),
        FontId::proportional(13.0),
        RUST,
    );
    let subtitle = stream.group.clone().unwrap_or_else(|| "En vivo".into());
    painter.text(
        egui::pos2(rect.center().x, rect.bottom() - 20.0),
        Align2::CENTER_CENTER,
        truncate(&subtitle, 24),
        FontId::proportional(10.5),
        MUTED,
    );

    let heart_rect = Rect::from_center_size(
        egui::pos2(rect.right() - 18.0, rect.top() + 18.0),
        Vec2::splat(28.0),
    );
    let heart = ui.interact(
        heart_rect,
        ui.id().with(("fav-grid", stream.id)),
        Sense::click(),
    );
    paint_icon(
        &painter,
        heart_rect,
        if favorite { Icon::HeartFilled } else { Icon::Heart },
        AMBER,
        heart.hovered(),
    );

    CardResponse {
        play: response.clicked() && !heart.hovered(),
        heart: heart.clicked(),
    }
}

fn text_input(ui: &mut Ui, value: &mut String, hint: &str, password: bool) {
    egui::Frame::new()
        .fill(SURFACE)
        .stroke(Stroke::new(1.0_f32, CARD_BORDER))
        .corner_radius(10)
        .inner_margin(egui::Margin::symmetric(10, 7))
        .show(ui, |ui| {
            let mut edit = egui::TextEdit::singleline(value)
                .hint_text(hint)
                .frame(false)
                .desired_width(f32::INFINITY);
            if password {
                edit = edit.password(true);
            }
            ui.add(edit);
        });
}

fn logo(ui: &mut Ui, rect: Rect, stream: &Stream, corner: u8) {
    let painter = ui.painter().clone();
    let tint = color_for(&stream.name);
    painter.rect_filled(rect, egui::CornerRadius::same(corner), tint);
    let initial = stream
        .name
        .chars()
        .find(|c| c.is_alphanumeric())
        .unwrap_or('?');
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        initial.to_uppercase().to_string(),
        FontId::proportional(rect.height() * 0.42),
        WHITE,
    );

    if let Some(url) = stream.logo.clone().filter(|url| !url.trim().is_empty()) {
        let image = egui::Image::new(url).fit_to_exact_size(rect.size());
        ui.put(rect, image);
    }
}

fn color_for(name: &str) -> Color32 {
    let hash = name.bytes().fold(0u32, |acc, byte| acc.wrapping_mul(31).wrapping_add(byte as u32));
    let palette = [
        Color32::from_rgb(140, 58, 42),
        Color32::from_rgb(173, 94, 40),
        Color32::from_rgb(120, 80, 120),
        Color32::from_rgb(46, 94, 110),
        Color32::from_rgb(90, 100, 60),
    ];
    palette[(hash as usize) % palette.len()]
}

fn truncate(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

// ---------------------------------------------------------------------------
// Red
// ---------------------------------------------------------------------------

fn session_headers_path() -> std::path::PathBuf {
    data_dir().join("session_headers.txt")
}

fn capture_path() -> String {
    std::env::var("RUSTY_CAPTURE")
        .unwrap_or_else(|_| "/tmp/opencode/magma/captured_streams.txt".to_string())
}

fn load_session_headers() -> Vec<(String, String)> {
    std::fs::read_to_string(session_headers_path())
        .map(|text| rusty_core::headers::parse_header_block(&text))
        .unwrap_or_default()
}

fn capture_record_for(id: i64) -> Option<(String, Vec<(String, String)>)> {
    let text = std::fs::read_to_string(capture_path()).ok()?;
    let mut found = None;
    for line in text.lines() {
        let Ok(record) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let url = record.get("url").and_then(|value| value.as_str()).unwrap_or("");
        if !url.contains("/stream/secure/") || !url.contains(&format!("/{id}.m3u8")) {
            continue;
        }
        let Some(headers) = record.get("request_headers").and_then(|value| value.as_object())
        else {
            continue;
        };
        let wanted = ["X-App", "X-Version", "X-Hash", "X-Did", "User-Agent"];
        let mut out = Vec::new();
        for key in wanted {
            let value = headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(key))
                .and_then(|(_, value)| value.as_str());
            if let Some(value) = value {
                out.push((key.to_string(), value.to_string()));
            }
        }
        if !out.is_empty() {
            found = Some((url.to_string(), out));
        }
    }
    found
}

fn latest_capture() -> Option<(String, Vec<(String, String)>)> {
    let text = std::fs::read_to_string(capture_path()).ok()?;
    let mut found = None;
    for line in text.lines() {
        let Ok(record) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let url = record.get("url").and_then(|value| value.as_str()).unwrap_or("");
        if !url.contains("/stream/secure/") {
            continue;
        }
        let Some(headers) = record.get("request_headers").and_then(|value| value.as_object())
        else {
            continue;
        };
        let wanted = ["X-App", "X-Version", "X-Hash", "X-Did", "User-Agent"];
        let mut out = Vec::new();
        for key in wanted {
            let value = headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(key))
                .and_then(|(_, value)| value.as_str());
            if let Some(value) = value {
                out.push((key.to_string(), value.to_string()));
            }
        }
        if !out.is_empty() {
            found = Some((url.to_string(), out));
        }
    }
    found
}

fn headers_from_capture(text: &str) -> Option<Vec<(String, String)>> {
    for line in text.lines().rev() {
        let Ok(record) = serde_json::from_str::<serde_json::Value>(line) else {
            continue;
        };
        let url = record.get("url").and_then(|value| value.as_str()).unwrap_or("");
        if !url.contains("/stream/secure/") {
            continue;
        }
        let Some(headers) = record.get("request_headers").and_then(|value| value.as_object())
        else {
            continue;
        };
        let wanted = ["X-App", "X-Version", "X-Hash", "X-Did", "User-Agent"];
        let mut out = Vec::new();
        for key in wanted {
            let found = headers
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case(key))
                .and_then(|(_, value)| value.as_str());
            if let Some(value) = found {
                out.push((key.to_string(), value.to_string()));
            }
        }
        if !out.is_empty() {
            return Some(out);
        }
    }
    None
}

/// Headers que espera el edge para servir video real.
fn media_headers(device: &str) -> Vec<(String, String)> {
    vec![
        ("X-App".to_string(), "di".to_string()),
        ("X-Version".to_string(), "10/1.0.9".to_string()),
        ("X-Did".to_string(), device.to_string()),
        ("User-Agent".to_string(), "Magma Player/10".to_string()),
    ]
}

const DALVIK_UA: &str =
    "Dalvik/2.1.0 (Linux; U; Android 14; Pixel 8 Pro Build/AP1A.240505.005)";

/// Pide a `/stream/gen/{id}` una URL/token de sesión para el vivo.
///
/// El panel exige el User-Agent de Android del cliente oficial; con eso
/// devuelve una URL `stream/secure/<token>/<id>.m3u8` válida.
fn resolve_live_url(playlist: &Playlist, id: i64, device: &str) -> Result<String, String> {
    // El panel responde 404 vacío cuando aplica rate-limit. Reintentamos en
    // silencio con espera creciente: la UI sigue mostrando "Generando…".
    resolve_live_url_with_delays(playlist, id, device, &[2, 3, 5, 8, 12])
}

fn resolve_live_url_with_delays(
    playlist: &Playlist,
    id: i64,
    device: &str,
    delays: &[u64],
) -> Result<String, String> {
    let endpoint = xtream::stream_gen_url(playlist, id);
    let body = format!("id={id}&cast=false&device={device}&code=");
    let mut last = String::from("el generador no respondió");
    for attempt in 0..=delays.len() {
        let result = ureq::post(&endpoint)
            .set("User-Agent", DALVIK_UA)
            .set("Content-Type", "application/x-www-form-urlencoded")
            .set("Accept", "text/plain, */*")
            .set("Accept-Encoding", "identity")
            .timeout(Duration::from_secs(10))
            .send_string(&body);
        match result {
            Ok(response) => match response.into_string() {
                Ok(text) => {
                    let text = text.trim();
                    if text.starts_with("http://") || text.starts_with("https://") {
                        return Ok(text.to_string());
                    }
                    if !text.is_empty() {
                        last = "Respuesta inesperada del generador".into();
                    }
                }
                Err(error) => last = format!("Respuesta inválida: {error}"),
            },
            Err(ureq::Error::Status(code, _)) => {
                last = format!("El generador respondió HTTP {code}")
            }
            Err(_) => last = "No se pudo conectar con el generador".into(),
        }
        if let Some(delay) = delays.get(attempt) {
            std::thread::sleep(Duration::from_secs(*delay));
        }
    }
    Err(last)
}

fn device_id() -> String {
    let path = data_dir().join("device_id");
    if let Ok(text) = std::fs::read_to_string(&path) {
        let text = text.trim();
        if text.len() == 16 && text.chars().all(|c| c.is_ascii_hexdigit()) {
            return text.to_string();
        }
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let id = format!(
        "{:016x}",
        (nanos as u64) ^ ((u64::from(std::process::id())) << 32)
    );
    let _ = std::fs::write(&path, &id);
    id
}

fn fetch_catalog(playlist: &Playlist) -> Result<Catalog, String> {
    if playlist.is_xtream() {
        match fetch_xtream(playlist) {
            Ok(catalog) => return Ok(catalog),
            Err(error) => {
                // Paneles viejos o con el API roto: se reintenta como M3U+.
                return match fetch_m3u_url(&xtream::m3u_plus_url(playlist)) {
                    Ok(catalog) => Ok(catalog),
                    Err(fallback) => Err(format!(
                        "{error}\nEl respaldo M3U+ tampoco funcionó: {fallback}"
                    )),
                };
            }
        }
    }
    fetch_m3u_url(&playlist.url)
}

fn fetch_xtream(playlist: &Playlist) -> Result<Catalog, String> {
    let live_categories = xtream::parse_categories(
        &get_json(&xtream::api_url(playlist, "get_live_categories", &[]))?,
        MediaType::Live,
    );
    std::thread::sleep(Duration::from_millis(1200));
    let mut live = xtream::parse_live_streams(
        &get_json(&xtream::api_url(playlist, "get_live_streams", &[]))?,
        playlist,
    );
    std::thread::sleep(Duration::from_millis(1200));
    let live_names: std::collections::HashMap<i64, String> = live_categories
        .iter()
        .map(|category| (category.id, category.name.clone()))
        .collect();
    for stream in &mut live {
        if stream.group.is_none() {
            stream.group = live_names.get(&stream.category_id).cloned();
        }
    }
    std::thread::sleep(Duration::from_millis(1200));
    let vod_categories = xtream::parse_categories(
        &get_json(&xtream::api_url(playlist, "get_vod_categories", &[]))?,
        MediaType::Movie,
    );
    let mut vod = xtream::parse_vod_streams(
        &get_json(&xtream::api_url(playlist, "get_vod_streams", &[]))?,
        playlist,
    );
    let vod_names: std::collections::HashMap<i64, String> = vod_categories
        .iter()
        .map(|category| (category.id, category.name.clone()))
        .collect();
    for stream in &mut vod {
        if stream.group.is_none() {
            stream.group = vod_names.get(&stream.category_id).cloned();
        }
    }

    std::thread::sleep(Duration::from_millis(1200));
    let series_categories = xtream::parse_categories(
        &get_json(&xtream::api_url(playlist, "get_series_categories", &[]))?,
        MediaType::Series,
    );
    std::thread::sleep(Duration::from_millis(1200));
    let series = xtream::parse_series(
        &get_json(&xtream::api_url(playlist, "get_series", &[]))?,
        playlist,
    );

    Ok(Catalog {
        live_categories,
        live,
        vod_categories,
        vod,
        series_categories,
        series,
    })
}

fn fetch_m3u_url(url: &str) -> Result<Catalog, String> {
    let mut text = String::new();
    let mut last = String::new();
    for attempt in 0..6 {
        let result = ureq::get(url)
            .set("User-Agent", "Magma Player/10")
            .set("Accept", "*/*")
            .set("Accept-Encoding", "identity")
            .timeout(Duration::from_secs(30))
            .call();
        match result {
            Ok(response) => match response.into_string() {
                Ok(body) => {
                    text = body;
                    break;
                }
                Err(error) => last = format!("Respuesta inválida: {error}"),
            },
            Err(ureq::Error::Status(code, _)) => {
                last = format!("El panel respondió HTTP {code} para la lista")
            }
            Err(_) => last = "No se pudo descargar la lista".into(),
        }
        std::thread::sleep(Duration::from_millis(300 + attempt * 300));
    }
    if text.is_empty() {
        return Err(last);
    }
    let base = Url::parse(url).ok();
    let entries = m3u::parse(&text, base.as_ref());

    let mut groups: Vec<(String, i64)> = Vec::new();
    for entry in &entries {
        let Some(group) = entry.group.as_deref() else {
            continue;
        };
        if group.trim().is_empty() {
            continue;
        }
        if !groups.iter().any(|(name, _)| name == group) {
            let id = i64::try_from(groups.len() + 1).unwrap_or(0);
            groups.push((group.to_string(), id));
        }
    }

    let categories: Vec<Category> = groups
        .iter()
        .map(|(name, id)| Category {
            id: *id,
            name: name.clone(),
            kind: MediaType::Live,
        })
        .collect();

    let mut streams = Vec::new();
    for (index, entry) in entries.into_iter().enumerate() {
        let category_id = entry
            .group
            .as_deref()
            .and_then(|group| groups.iter().find(|(name, _)| name == group))
            .map(|(_, id)| *id)
            .unwrap_or(0);
        streams.push(Stream {
            id: i64::try_from(index + 1).unwrap_or(0),
            name: entry.name,
            url: entry.url,
            logo: entry.logo,
            group: entry.group,
            kind: entry.kind,
            category_id,
            headers: entry.headers,
            container: None,
            extension: None,
            has_direct_url: true,
            year: None,
            rating: None,
            series_id: None,
            season: None,
            episode: None,
        });
    }

    Ok(Catalog {
        live_categories: categories,
        live: streams,
        vod_categories: Vec::new(),
        vod: Vec::new(),
        series_categories: Vec::new(),
        series: Vec::new(),
    })
}

pub(crate) fn get_json_once(url: &str) -> Result<serde_json::Value, String> {
    let result = ureq::get(url)
        // El panel filtra las fichas por el UA del cliente Android: con
        // "Magma Player/10" devuelve 404; con el UA Dalvik devuelve 200.
        .set("User-Agent", DALVIK_UA)
        .set("Accept", "*/*")
        .set("Accept-Encoding", "identity")
        .timeout(Duration::from_secs(15))
        .call();
    match result {
        Ok(response) => response
            .into_json()
            .map_err(|error| format!("JSON inválido: {error}")),
        // La app original parsea el cuerpo aunque el status sea 404. Algunos
        // paneles devuelven la ficha con un status raro; si el cuerpo es JSON
        // válido, lo aceptamos.
        Err(ureq::Error::Status(code, response)) => {
            let body = response.into_string().unwrap_or_default();
            match serde_json::from_str::<serde_json::Value>(&body) {
                Ok(value) => Ok(value),
                Err(_) => Err(format!("El panel respondió HTTP {code}")),
            }
        }
        Err(_) => Err("No se pudo conectar con el panel".into()),
    }
}

fn get_json(url: &str) -> Result<serde_json::Value, String> {
    let mut last = String::from("sin respuesta del panel");
    let delays = [1u64, 2, 3, 4, 5];
    for attempt in 0..6 {
        match get_json_once(url) {
            Ok(value) => return Ok(value),
            Err(error) => last = error,
        }
        if let Some(delay) = delays.get(attempt) {
            std::thread::sleep(Duration::from_secs(*delay));
        }
    }
    Err(last)
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detecta_get_php_de_magma() {
        let playlist = playlist_from_input(
            "http://panel.example:8080/get.php?username=juan&password=secreto&type=m3u_plus&output=ts",
            "",
        )
        .unwrap();
        assert!(playlist.is_xtream());
        assert_eq!(playlist.url, "http://panel.example:8080");
        assert_eq!(playlist.username, "juan");
        assert_eq!(playlist.password, "secreto");
        assert_eq!(playlist.name, "panel.example:8080");
    }

    #[test]
    fn acepta_m3u_comun() {
        let playlist =
            playlist_from_input("https://lista.example/tv.m3u8", "Casa").unwrap();
        assert!(!playlist.is_xtream());
        assert_eq!(playlist.url, "https://lista.example/tv.m3u8");
        assert_eq!(playlist.name, "Casa");
    }

    #[test]
    fn agrega_esquema_si_falta() {
        let playlist = playlist_from_input("servidor.example/lista.m3u", "").unwrap();
        assert_eq!(playlist.url, "http://servidor.example/lista.m3u");
    }

    #[test]
    fn get_php_sin_credenciales_queda_como_m3u() {
        let playlist =
            playlist_from_input("http://panel/get.php?type=m3u_plus", "").unwrap();
        assert!(!playlist.is_xtream());
    }

    #[test]
    fn formulario_xtream() {
        let form = Form {
            url: "panel.example:25461".into(),
            name: "Casa".into(),
            username: "user".into(),
            password: "pass".into(),
            stream_base: String::new(),
            xtream: true,
        };
        let playlist = playlist_from_form(&form).unwrap();
        assert_eq!(playlist.url, "http://panel.example:25461");
        assert!(playlist.is_xtream());
    }

    #[test]
    fn formulario_con_host_de_streaming() {
        let form = Form {
            url: "tv.example".into(),
            name: "Casa".into(),
            username: "u".into(),
            password: "p".into(),
            stream_base: "stream.example:8080".into(),
            xtream: true,
        };
        let playlist = playlist_from_form(&form).unwrap();
        assert_eq!(playlist.stream_base, "http://stream.example:8080");
    }

    #[test]
    fn reintenta_el_token_tras_un_404() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").expect("listener");
        let port = listener.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            for (index, _) in (0..2).enumerate() {
                let (mut stream, _) = listener.accept().expect("accept");
                let mut request = [0u8; 4096];
                let _ = stream.read(&mut request);
                let body = if index == 0 {
                    String::new()
                } else {
                    format!("http://127.0.0.1:{port}/stream/secure/token/1.m3u8")
                };
                let status = if index == 0 {
                    "404 Not Found"
                } else {
                    "200 OK"
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
            }
        });

        let playlist = Playlist::xtream(
            format!("http://127.0.0.1:{port}"),
            "prueba",
            "user",
            "pass",
        );
        let url = resolve_live_url_with_delays(
            &playlist,
            1,
            "0123456789abcdef",
            &[0],
        )
        .expect("segundo intento");
        assert!(url.contains("/stream/secure/token/1.m3u8"));
        server.join().expect("server");
    }

    #[test]
    #[ignore]
    fn resuelve_token_contra_panel_real() {
        let (Ok(host), Ok(user), Ok(pass)) = (
            std::env::var("RUSTY_HOST"),
            std::env::var("RUSTY_USER"),
            std::env::var("RUSTY_PASS"),
        ) else {
            return;
        };
        let playlist = Playlist::xtream(host, "test", user, pass);
        let url = resolve_live_url(&playlist, 874, "0123456789abcdef").expect("token");
        assert!(url.contains("/stream/secure/"));
        if let Ok(path) = std::env::var("RUSTY_TOKEN_OUT") {
            let _ = std::fs::write(path, url);
        }
    }

    #[test]
    fn parsea_headers_de_la_captura() {
        let line = r#"{"url":"http://panel/stream/secure/token/1.m3u8","request_headers":{"X-App":"di","X-Version":"10/1.0.9","X-Hash":"abc","X-Did":"0123456789abcdef","User-Agent":"Magma Player/10"}}"#;
        let headers = headers_from_capture(line).expect("headers");
        assert_eq!(headers.len(), 5);
        assert!(headers.iter().any(|(k, v)| k == "X-Hash" && v == "abc"));
    }

    #[test]
    fn recorta_nombres_largos() {
        assert_eq!(truncate("corto", 10), "corto");
        assert_eq!(truncate("una cadena larga", 8), "una cad…");
    }

    #[test]
    fn la_barra_mapea_el_click_al_tiempo() {
        let rect = Rect::from_min_size(egui::pos2(100.0, 0.0), Vec2::new(400.0, 14.0));
        assert!((time_at_x(rect, 100.0, 1000.0) - 0.0).abs() < 0.01);
        assert!((time_at_x(rect, 300.0, 1000.0) - 500.0).abs() < 0.01);
        assert!((time_at_x(rect, 500.0, 1000.0) - 1000.0).abs() < 0.01);
        assert!((time_at_x(rect, 50.0, 1000.0) - 0.0).abs() < 0.01);
        assert!((time_at_x(rect, 600.0, 1000.0) - 1000.0).abs() < 0.01);
    }

    #[test]
    fn siguiente_episodio_en_la_misma_temporada() {
        let series = Series {
            id: 10,
            name: "Serie".into(),
            cover: Some("http://cover".into()),
            ..Default::default()
        };
        let info = SeriesInfo {
            info: series.clone(),
            seasons: vec![
                rusty_core::model::Season {
                    number: 1,
                    episodes: vec![
                        Episode {
                            id: 11,
                            season: 1,
                            number: 1,
                            title: "E1".into(),
                            ..Default::default()
                        },
                        Episode {
                            id: 12,
                            season: 1,
                            number: 2,
                            title: "E2".into(),
                            ..Default::default()
                        },
                    ],
                },
                rusty_core::model::Season {
                    number: 2,
                    episodes: vec![Episode {
                        id: 21,
                        season: 2,
                        number: 1,
                        title: "E2.1".into(),
                        ..Default::default()
                    }],
                },
            ],
        };
        let next = next_episode_from_info(&series, &info, 1, 1).expect("siguiente");
        assert_eq!(next.id, 12);
        assert_eq!(next.season, Some(1));
        assert_eq!(next.episode, Some(2));
        assert_eq!(next.logo.as_deref(), Some("http://cover"));
    }

    #[test]
    fn siguiente_episodio_salta_de_temporada() {
        let series = Series {
            id: 10,
            name: "Serie".into(),
            ..Default::default()
        };
        let info = SeriesInfo {
            info: series.clone(),
            seasons: vec![
                rusty_core::model::Season {
                    number: 1,
                    episodes: vec![Episode {
                        id: 11,
                        season: 1,
                        number: 1,
                        title: "E1".into(),
                        ..Default::default()
                    }],
                },
                rusty_core::model::Season {
                    number: 2,
                    episodes: vec![Episode {
                        id: 21,
                        season: 2,
                        number: 1,
                        title: "E2.1".into(),
                        ..Default::default()
                    }],
                },
            ],
        };
        let next = next_episode_from_info(&series, &info, 1, 1).expect("siguiente");
        assert_eq!(next.id, 21);
        assert_eq!(next.season, Some(2));
        assert_eq!(next.episode, Some(1));
    }

    #[test]
    fn no_hay_siguiente_al_final_de_la_serie() {
        let series = Series {
            id: 10,
            name: "Serie".into(),
            ..Default::default()
        };
        let info = SeriesInfo {
            info: series.clone(),
            seasons: vec![rusty_core::model::Season {
                number: 1,
                episodes: vec![Episode {
                    id: 11,
                    season: 1,
                    number: 1,
                    title: "E1".into(),
                    ..Default::default()
                }],
            }],
        };
        assert!(next_episode_from_info(&series, &info, 1, 1).is_none());
    }

    #[test]
    fn la_clave_de_historial_de_series_no_colisiona() {
        let a = Stream {
            id: 11,
            kind: MediaType::Series,
            series_id: Some(4616),
            season: Some(1),
            episode: Some(1),
            ..Default::default()
        };
        let b = Stream {
            id: 11,
            kind: MediaType::Series,
            series_id: Some(4615),
            season: Some(1),
            episode: Some(1),
            ..Default::default()
        };
        assert_ne!(history_item_id(&a), history_item_id(&b));
        let movie = Stream {
            id: 11,
            kind: MediaType::Movie,
            ..Default::default()
        };
        assert_eq!(history_item_id(&movie), 11);
    }
}
