//! Motor de reproducción embebido basado en **libmpv**.
//!
//! A diferencia de la versión anterior (un proceso `mpv` y su socket IPC),
//! acá libmpv vive dentro del proceso. El video se decodifica en un hilo
//! propio y se entrega a la UI como cuadros RGB listos para subir a una
//! textura de egui. Cambiar de canal es un `loadfile replace`: no se cierra
//! ningún proceso y nunca queda el reproductor "muerto".
//!
//! libmpv se carga en tiempo de ejecución (no enlazado): si no está
//! instalado, la app sigue funcionando y avisa al intentar reproducir.

use libloading::Library;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PlayerError {
    #[error("no se encontró libmpv: {0}")]
    Library(String),
    #[error("libmpv no pudo iniciarse: {0}")]
    Init(String),
    #[error("mpv rechazó el comando: {0}")]
    Command(String),
    #[error("el reproductor no está activo")]
    NotRunning,
}

pub type Result<T> = std::result::Result<T, PlayerError>;

#[derive(Debug, Clone, Default)]
pub struct PlayRequest {
    pub url: String,
    pub title: String,
    pub headers: Vec<(String, String)>,
    /// Posición inicial en segundos ("continuar viendo").
    pub start_at: Option<f64>,
}

/// Un cuadro de video en formato `rgb0` (4 bytes por píxel, el último sin
/// usar). La UI lo convierte a una textura opaca.
#[derive(Clone, Default)]
pub struct VideoFrame {
    pub width: usize,
    pub height: usize,
    pub generation: u64,
    pub rgb0: Vec<u8>,
}

pub trait PlaybackEngine {
    fn play(&mut self, request: &PlayRequest) -> Result<()>;
    fn pause(&mut self, paused: bool) -> Result<()>;
    fn seek(&mut self, seconds: f64) -> Result<()>;
    fn set_volume(&mut self, volume: f64) -> Result<()>;
    fn stop(&mut self) -> Result<()>;
    fn is_running(&self) -> bool;
    fn position(&mut self) -> Option<f64> {
        None
    }
    fn duration(&mut self) -> Option<f64> {
        None
    }
    fn is_idle(&mut self) -> bool {
        false
    }
}

// ---------------------------------------------------------------------------
// FFI mínima de libmpv
// ---------------------------------------------------------------------------

#[repr(C)]
struct MpvHandle {
    _private: [u8; 0],
}

#[repr(C)]
struct MpvRenderContext {
    _private: [u8; 0],
}

#[repr(C)]
struct MpvRenderParam {
    kind: c_int,
    data: *mut c_void,
}

const MPV_RENDER_PARAM_INVALID: c_int = 0;
const MPV_RENDER_PARAM_API_TYPE: c_int = 1;
const MPV_RENDER_PARAM_SW_SIZE: c_int = 17;
const MPV_RENDER_PARAM_SW_FORMAT: c_int = 18;
const MPV_RENDER_PARAM_SW_STRIDE: c_int = 19;
const MPV_RENDER_PARAM_SW_POINTER: c_int = 20;
const MPV_RENDER_UPDATE_FRAME: u64 = 1 << 0;

const MPV_FORMAT_FLAG: c_int = 3;
const MPV_FORMAT_DOUBLE: c_int = 5;

type CreateFn = unsafe extern "C" fn() -> *mut MpvHandle;
type InitializeFn = unsafe extern "C" fn(*mut MpvHandle) -> c_int;
type TerminateFn = unsafe extern "C" fn(*mut MpvHandle);
type SetStringFn = unsafe extern "C" fn(*mut MpvHandle, *const c_char, *const c_char) -> c_int;
type GetPropertyFn =
    unsafe extern "C" fn(*mut MpvHandle, *const c_char, c_int, *mut c_void) -> c_int;
type CommandFn = unsafe extern "C" fn(*mut MpvHandle, *const *const c_char) -> c_int;
type ErrorStringFn = unsafe extern "C" fn(c_int) -> *const c_char;
type RenderCreateFn = unsafe extern "C" fn(
    *mut *mut MpvRenderContext,
    *mut MpvHandle,
    *mut MpvRenderParam,
) -> c_int;
type RenderFreeFn = unsafe extern "C" fn(*mut MpvRenderContext);
type RenderUpdateFn = unsafe extern "C" fn(*mut MpvRenderContext) -> u64;
type RenderRenderFn = unsafe extern "C" fn(*mut MpvRenderContext, *mut MpvRenderParam) -> c_int;

/// Punteros a las funciones de la libmpv cargada.
struct MpvLib {
    _library: Library,
    create: CreateFn,
    initialize: InitializeFn,
    terminate_destroy: TerminateFn,
    set_option_string: SetStringFn,
    set_property_string: SetStringFn,
    get_property: GetPropertyFn,
    command: CommandFn,
    error_string: ErrorStringFn,
    render_create: RenderCreateFn,
    render_free: RenderFreeFn,
    render_update: RenderUpdateFn,
    render_render: RenderRenderFn,
}

impl MpvLib {
    fn load() -> std::result::Result<Self, String> {
        let mut candidates = Vec::new();
        if let Ok(path) = std::env::var("RUSTY_LIBMPV") {
            candidates.push(path);
        }
        if cfg!(windows) {
            candidates.extend([
                "libmpv-2.dll".to_string(),
                "mpv-2.dll".to_string(),
                "libmpv.dll".to_string(),
            ]);
        } else {
            candidates.extend([
                "libmpv.so.2".to_string(),
                "libmpv.so".to_string(),
                "libmpv.dylib".to_string(),
            ]);
        }

        let mut errors = Vec::new();
        for candidate in candidates {
            let library = match unsafe { Library::new(&candidate) } {
                Ok(library) => library,
                Err(error) => {
                    errors.push(format!("{candidate}: {error}"));
                    continue;
                }
            };
            match unsafe { Self::from_library(library) } {
                Ok(lib) => return Ok(lib),
                Err(error) => errors.push(format!("{candidate}: {error}")),
            }
        }
        Err(errors.join(" · "))
    }

    unsafe fn from_library(library: Library) -> std::result::Result<Self, String> {
        macro_rules! sym {
            ($name:literal, $ty:ty) => {{
                let symbol: libloading::Symbol<$ty> = library
                    .get(concat!($name, "\0").as_bytes())
                    .map_err(|error| format!("{}: {error}", $name))?;
                *symbol
            }};
        }
        Ok(Self {
            create: sym!("mpv_create", CreateFn),
            initialize: sym!("mpv_initialize", InitializeFn),
            terminate_destroy: sym!("mpv_terminate_destroy", TerminateFn),
            set_option_string: sym!("mpv_set_option_string", SetStringFn),
            set_property_string: sym!("mpv_set_property_string", SetStringFn),
            get_property: sym!("mpv_get_property", GetPropertyFn),
            command: sym!("mpv_command", CommandFn),
            error_string: sym!("mpv_error_string", ErrorStringFn),
            render_create: sym!("mpv_render_context_create", RenderCreateFn),
            render_free: sym!("mpv_render_context_free", RenderFreeFn),
            render_update: sym!("mpv_render_context_update", RenderUpdateFn),
            render_render: sym!("mpv_render_context_render", RenderRenderFn),
            _library: library,
        })
    }

    fn error_text(&self, code: c_int) -> String {
        let text = unsafe {
            let pointer = (self.error_string)(code);
            if pointer.is_null() {
                format!("código {code}")
            } else {
                CStr::from_ptr(pointer).to_string_lossy().into_owned()
            }
        };
        text
    }
}

// ---------------------------------------------------------------------------
// Cuadro compartido con la UI
// ---------------------------------------------------------------------------

struct SharedFrame {
    width: usize,
    height: usize,
    data: Vec<u32>,
    generation: u64,
}

impl Default for SharedFrame {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            data: Vec::new(),
            generation: 0,
        }
    }
}

struct RenderShared {
    width: AtomicU32,
    height: AtomicU32,
    shutdown: AtomicBool,
    frame: Mutex<SharedFrame>,
    error: Mutex<Option<String>>,
}

impl Default for RenderShared {
    fn default() -> Self {
        Self {
            width: AtomicU32::new(0),
            height: AtomicU32::new(0),
            shutdown: AtomicBool::new(false),
            frame: Mutex::new(SharedFrame::default()),
            error: Mutex::new(None),
        }
    }
}

impl RenderShared {
    fn size(&self) -> (usize, usize) {
        (
            self.width.load(Ordering::Relaxed) as usize,
            self.height.load(Ordering::Relaxed) as usize,
        )
    }

    fn set_error(&self, error: String) {
        if let Ok(mut slot) = self.error.lock() {
            *slot = Some(error);
        }
    }

    fn take_error(&self) -> Option<String> {
        self.error.lock().ok().and_then(|slot| slot.clone())
    }
}

// ---------------------------------------------------------------------------
// Reproductor
// ---------------------------------------------------------------------------

struct RenderThread {
    shared: Arc<RenderShared>,
    join: Option<JoinHandle<()>>,
}

impl RenderThread {
    fn spawn(
        lib: Arc<MpvLib>,
        handle: *mut MpvHandle,
    ) -> std::result::Result<(Self, mpsc::Receiver<std::result::Result<(), String>>), String>
    {
        let shared = Arc::new(RenderShared::default());
        let (ready_tx, ready_rx) = mpsc::channel();
        let thread_shared = Arc::clone(&shared);
        // El puntero se pasa como usize: los punteros crudos no son `Send`,
        // pero el handle de mpv es seguro de usar entre hilos.
        let handle_address = handle as usize;
        let join = thread::Builder::new()
            .name("rusty-libmpv".into())
            .spawn(move || {
                render_loop(lib, handle_address as *mut MpvHandle, thread_shared, ready_tx);
            })
            .map_err(|error| error.to_string())?;
        Ok((
            Self {
                shared,
                join: Some(join),
            },
            ready_rx,
        ))
    }
}

impl Drop for RenderThread {
    fn drop(&mut self) {
        self.shared.shutdown.store(true, Ordering::Relaxed);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn render_loop(
    lib: Arc<MpvLib>,
    handle: *mut MpvHandle,
    shared: Arc<RenderShared>,
    ready: mpsc::Sender<std::result::Result<(), String>>,
) {
    let api = b"sw\0";
    let mut create_params = [
        MpvRenderParam {
            kind: MPV_RENDER_PARAM_API_TYPE,
            data: api.as_ptr() as *mut c_void,
        },
        MpvRenderParam {
            kind: MPV_RENDER_PARAM_INVALID,
            data: std::ptr::null_mut(),
        },
    ];
    let mut render_context: *mut MpvRenderContext = std::ptr::null_mut();
    let code = unsafe { (lib.render_create)(&mut render_context, handle, create_params.as_mut_ptr()) };
    if code < 0 {
        let error = format!("render API: {}", lib.error_text(code));
        shared.set_error(error.clone());
        let _ = ready.send(Err(error));
        return;
    }
    let _ = ready.send(Ok(()));

    let mut scratch: Vec<u32> = Vec::new();
    let mut current = (0usize, 0usize);
    let mut force = false;

    loop {
        if shared.shutdown.load(Ordering::Relaxed) {
            break;
        }
        let (width, height) = shared.size();
        if width < 2 || height < 2 {
            thread::sleep(Duration::from_millis(8));
            continue;
        }
        if current != (width, height) {
            scratch = vec![0u32; width * height];
            current = (width, height);
            force = true;
        }

        let flags = unsafe { (lib.render_update)(render_context) };
        if flags & MPV_RENDER_UPDATE_FRAME == 0 && !force {
            thread::sleep(Duration::from_millis(3));
            continue;
        }
        force = false;

        let mut size = [width as c_int, height as c_int];
        let mut stride: usize = width * 4;
        let mut format = *b"rgb0\0";
        let mut params = [
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_SW_SIZE,
                data: size.as_mut_ptr() as *mut c_void,
            },
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_SW_FORMAT,
                data: format.as_mut_ptr() as *mut c_void,
            },
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_SW_STRIDE,
                data: &mut stride as *mut usize as *mut c_void,
            },
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_SW_POINTER,
                data: scratch.as_mut_ptr() as *mut c_void,
            },
            MpvRenderParam {
                kind: MPV_RENDER_PARAM_INVALID,
                data: std::ptr::null_mut(),
            },
        ];
        let code = unsafe { (lib.render_render)(render_context, params.as_mut_ptr()) };
        if code < 0 {
            thread::sleep(Duration::from_millis(10));
            continue;
        }

        if let Ok(mut frame) = shared.frame.lock() {
            std::mem::swap(&mut frame.data, &mut scratch);
            frame.width = width;
            frame.height = height;
            frame.generation = frame.generation.wrapping_add(1);
        }
        if scratch.len() != width * height {
            scratch = vec![0u32; width * height];
        }
    }

    unsafe { (lib.render_free)(render_context) };
}

struct PlayerInner {
    lib: Arc<MpvLib>,
    handle: *mut MpvHandle,
    render: RenderThread,
}

impl Drop for PlayerInner {
    fn drop(&mut self) {
        // Primero el hilo de render (libera el contexto), después el core.
        self.render.shared.shutdown.store(true, Ordering::Relaxed);
        if let Some(join) = self.render.join.take() {
            let _ = join.join();
        }
        unsafe { (self.lib.terminate_destroy)(self.handle) };
    }
}

impl PlayerInner {
    fn command(&self, args: &[&str]) -> Result<()> {
        let strings: Vec<CString> = args
            .iter()
            .map(|arg| CString::new(*arg))
            .collect::<std::result::Result<_, _>>()
            .map_err(|_| PlayerError::Command("argumento con byte nulo".into()))?;
        let mut pointers: Vec<*const c_char> = strings.iter().map(|value| value.as_ptr()).collect();
        pointers.push(std::ptr::null());
        let code = unsafe { (self.lib.command)(self.handle, pointers.as_ptr()) };
        if code < 0 {
            Err(PlayerError::Command(self.lib.error_text(code)))
        } else {
            Ok(())
        }
    }

    fn set_property(&self, name: &str, value: &str) -> Result<()> {
        let name = CString::new(name)
            .map_err(|_| PlayerError::Command("propiedad con byte nulo".into()))?;
        let value = CString::new(value)
            .map_err(|_| PlayerError::Command("valor con byte nulo".into()))?;
        let code = unsafe {
            (self.lib.set_property_string)(self.handle, name.as_ptr(), value.as_ptr())
        };
        if code < 0 {
            Err(PlayerError::Command(self.lib.error_text(code)))
        } else {
            Ok(())
        }
    }

    fn property_double(&self, name: &str) -> Option<f64> {
        let name = CString::new(name).ok()?;
        let mut value: f64 = 0.0;
        let code = unsafe {
            (self.lib.get_property)(
                self.handle,
                name.as_ptr(),
                MPV_FORMAT_DOUBLE,
                &mut value as *mut f64 as *mut c_void,
            )
        };
        (code >= 0).then_some(value)
    }

    fn property_flag(&self, name: &str) -> Option<bool> {
        let name = CString::new(name).ok()?;
        let mut value: c_int = 0;
        let code = unsafe {
            (self.lib.get_property)(
                self.handle,
                name.as_ptr(),
                MPV_FORMAT_FLAG,
                &mut value as *mut c_int as *mut c_void,
            )
        };
        (code >= 0).then_some(value != 0)
    }

    fn clear_frame(&self) {
        if let Ok(mut frame) = self.render.shared.frame.lock() {
            frame.data.clear();
            frame.width = 0;
            frame.height = 0;
            frame.generation = frame.generation.wrapping_add(1);
        }
    }
}

/// Reproductor embebido. Si libmpv no está disponible, se guarda el error y
/// la app puede seguir navegando el catálogo.
pub struct EmbeddedPlayer {
    inner: Option<PlayerInner>,
    init_error: Option<String>,
}

impl Default for EmbeddedPlayer {
    fn default() -> Self {
        Self::new()
    }
}

impl EmbeddedPlayer {
    pub fn new() -> Self {
        match Self::try_new() {
            Ok(inner) => Self {
                inner: Some(inner),
                init_error: None,
            },
            Err(error) => Self {
                inner: None,
                init_error: Some(error.to_string()),
            },
        }
    }

    fn try_new() -> Result<PlayerInner> {
        let lib = Arc::new(MpvLib::load().map_err(PlayerError::Library)?);
        let handle = unsafe { (lib.create)() };
        if handle.is_null() {
            return Err(PlayerError::Init("mpv_create devolvió NULL".into()));
        }

        let mut options: Vec<(&str, &str)> = vec![
            ("vo", "libmpv"),
            ("idle", "yes"),
            ("keep-open", "no"),
            ("terminal", "no"),
            ("audio-client-name", "Rusty Player"),
            ("input-default-bindings", "no"),
            ("input-vo-keyboard", "no"),
            ("osc", "no"),
            ("osd-level", "0"),
            // El render por software no puede usar superficies de decodificación
            // por hardware: decodificamos en CPU.
            ("hwdec", "no"),
            ("user-agent", "RustyPlayer/0.2"),
            ("demuxer-lavf-o", "live_start_index=0"),
            ("network-timeout", "20"),
            ("cache", "yes"),
            ("cache-secs", "20"),
            ("video-timing-offset", "0"),
            ("sub-auto", "no"),
            ("audio-file-auto", "no"),
            ("ytdl", "no"),
        ];
        // Solo para pruebas sin audio (RUSTY_MPV_AO=null).
        let test_ao = std::env::var("RUSTY_MPV_AO").ok();
        if let Some(ao) = &test_ao {
            options.push(("ao", ao.as_str()));
        }
        for &(name, value) in &options {
            let name_c = CString::new(name).unwrap();
            let value_c = CString::new(value).unwrap();
            let code =
                unsafe { (lib.set_option_string)(handle, name_c.as_ptr(), value_c.as_ptr()) };
            if code < 0 {
                let error = lib.error_text(code);
                unsafe { (lib.terminate_destroy)(handle) };
                return Err(PlayerError::Init(format!("{name}: {error}")));
            }
        }

        let code = unsafe { (lib.initialize)(handle) };
        if code < 0 {
            let error = lib.error_text(code);
            unsafe { (lib.terminate_destroy)(handle) };
            return Err(PlayerError::Init(error));
        }

        let (render, ready) = RenderThread::spawn(Arc::clone(&lib), handle)
            .map_err(|error| {
                unsafe { (lib.terminate_destroy)(handle) };
                PlayerError::Init(format!("hilo de video: {error}"))
            })?;
        match ready.recv_timeout(Duration::from_secs(4)) {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                drop(render);
                unsafe { (lib.terminate_destroy)(handle) };
                return Err(PlayerError::Init(error));
            }
            Err(_) => {
                drop(render);
                unsafe { (lib.terminate_destroy)(handle) };
                return Err(PlayerError::Init(
                    "el render API de libmpv no respondió".into(),
                ));
            }
        }

        let player = PlayerInner {
            lib,
            handle,
            render,
        };
        let _ = player.set_property("volume", "100");
        let _ = player.set_property("pause", "no");
        Ok(player)
    }

    /// Pide el tamaño de la superficie de video (en píxeles físicos). El
    /// hilo de render lo aplica en el próximo cuadro.
    pub fn set_surface_size(&self, width: u32, height: u32) {
        let Some(inner) = &self.inner else {
            return;
        };
        let width = width.clamp(2, 1920);
        let height = height.clamp(2, 1080);
        inner
            .render
            .shared
            .width
            .store(width, Ordering::Relaxed);
        inner
            .render
            .shared
            .height
            .store(height, Ordering::Relaxed);
    }

    /// Generación del último cuadro. La UI la compara antes de copiar el
    /// buffer completo, para no duplicar megabytes a 60 fps.
    pub fn frame_generation(&self) -> u64 {
        self.inner
            .as_ref()
            .and_then(|inner| inner.render.shared.frame.lock().ok())
            .map(|frame| frame.generation)
            .unwrap_or(0)
    }

    /// Último cuadro completo, o `None` si todavía no hay video.
    pub fn latest_frame(&self) -> Option<VideoFrame> {
        let inner = self.inner.as_ref()?;
        let frame = inner.render.shared.frame.lock().ok()?;
        if frame.data.is_empty() || frame.width == 0 || frame.height == 0 {
            return None;
        }
        let bytes = unsafe {
            std::slice::from_raw_parts(
                frame.data.as_ptr() as *const u8,
                frame.data.len() * std::mem::size_of::<u32>(),
            )
        };
        Some(VideoFrame {
            width: frame.width,
            height: frame.height,
            generation: frame.generation,
            rgb0: bytes.to_vec(),
        })
    }

    pub fn clear_frame(&self) {
        if let Some(inner) = &self.inner {
            inner.clear_frame();
        }
    }

    pub fn init_error(&self) -> Option<&str> {
        self.init_error.as_deref()
    }

    fn player(&self) -> Result<&PlayerInner> {
        self.inner.as_ref().ok_or_else(|| {
            PlayerError::NotRunning
        })
    }

    fn ensure_ready(&self) -> Result<&PlayerInner> {
        if let Some(error) = self
            .inner
            .as_ref()
            .and_then(|inner| inner.render.shared.take_error())
        {
            return Err(PlayerError::Init(error));
        }
        self.player()
    }
}

impl PlaybackEngine for EmbeddedPlayer {
    fn play(&mut self, request: &PlayRequest) -> Result<()> {
        let inner = self.ensure_ready()?;
        // Una lista vacía limpia los headers del stream anterior.
        inner.set_property("http-header-fields", &header_field_string(&request.headers))?;
        // `start` es una opción de archivo: hay que fijarla antes de loadfile
        // y también resetearla a 0 cuando no hay resume.
        inner.set_property("start", &format!("{:.3}", request.start_at.unwrap_or(0.0)))?;
        inner.set_property("pause", "no")?;
        inner.command(&["loadfile", &request.url, "replace"])?;
        inner.clear_frame();
        Ok(())
    }

    fn pause(&mut self, paused: bool) -> Result<()> {
        self.ensure_ready()?
            .set_property("pause", if paused { "yes" } else { "no" })
    }

    fn seek(&mut self, seconds: f64) -> Result<()> {
        let value = format!("{:.3}", seconds.max(0.0));
        self.ensure_ready()?
            .command(&["seek", &value, "absolute"])
    }

    fn set_volume(&mut self, volume: f64) -> Result<()> {
        let inner = self.ensure_ready()?;
        inner.set_property("volume", &format!("{volume:.1}"))
    }

    fn stop(&mut self) -> Result<()> {
        let inner = self.ensure_ready()?;
        inner.command(&["stop"])?;
        inner.clear_frame();
        Ok(())
    }

    fn is_running(&self) -> bool {
        self.inner.is_some()
    }

    fn position(&mut self) -> Option<f64> {
        self.inner.as_ref()?.property_double("time-pos")
    }

    fn duration(&mut self) -> Option<f64> {
        self.inner.as_ref()?.property_double("duration")
    }

    fn is_idle(&mut self) -> bool {
        self.inner
            .as_ref()
            .and_then(|inner| inner.property_flag("idle-active"))
            .unwrap_or(true)
    }
}

/// Convierte headers a la lista que entiende mpv (`Header: valor` separados
/// por comas). Las comas y barras invertidas dentro de un valor se escapan.
pub fn header_field_string(headers: &[(String, String)]) -> String {
    headers
        .iter()
        .map(|(name, value)| {
            format!(
                "{}: {}",
                escape_header_component(name),
                escape_header_component(value)
            )
        })
        .collect::<Vec<_>>()
        .join(",")
}

fn escape_header_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for character in value.chars() {
        if character == '\\' || character == ',' {
            out.push('\\');
        }
        out.push(character);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers_como_lista_escapada() {
        let text = header_field_string(&[
            ("User-Agent".into(), "Magma Player/10".into()),
            ("X-Test".into(), "uno,dos".into()),
        ]);
        assert_eq!(
            text,
            "User-Agent: Magma Player/10,X-Test: uno\\,dos"
        );
    }

    #[test]
    fn headers_vacios() {
        assert_eq!(header_field_string(&[]), "");
    }

    #[test]
    fn arranca_en_la_posicion_pedida() {
        let Ok(video) = std::env::var("RUSTY_TEST_VIDEO_A") else {
            return;
        };
        let mut player = EmbeddedPlayer::new();
        assert!(
            player.init_error().is_none(),
            "libmpv: {:?}",
            player.init_error()
        );
        player.set_surface_size(320, 180);
        player
            .play(&PlayRequest {
                url: video,
                start_at: Some(40.0),
                ..Default::default()
            })
            .expect("video con resume");
        let baseline = player.frame_generation();
        wait_frame(&player, baseline).expect("cuadro");
        let mut position = 0.0;
        for _ in 0..100 {
            position = player.position().unwrap_or(0.0);
            if position >= 35.0 {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        assert!(position >= 35.0, "posición inesperada: {position}");
    }

    #[test]
    fn cambia_de_video_sin_reiniciar() {
        let (Ok(first), Ok(second)) = (
            std::env::var("RUSTY_TEST_VIDEO_A"),
            std::env::var("RUSTY_TEST_VIDEO_B"),
        ) else {
            return;
        };
        let mut player = EmbeddedPlayer::new();
        assert!(
            player.init_error().is_none(),
            "libmpv: {:?}",
            player.init_error()
        );
        player.set_surface_size(320, 180);
        player
            .play(&PlayRequest {
                url: first,
                ..Default::default()
            })
            .expect("primer video");
        let baseline = player.frame_generation();
        let first_frame = wait_frame(&player, baseline).expect("cuadro del primer video");

        player
            .play(&PlayRequest {
                url: second,
                ..Default::default()
            })
            .expect("cambio de video");
        let baseline = player.frame_generation();
        let second_frame = wait_frame(&player, baseline).expect("cuadro del segundo video");
        assert!(second_frame.generation > first_frame.generation);
        assert!(!player.is_idle());
    }

    fn wait_frame(player: &EmbeddedPlayer, after: u64) -> Option<VideoFrame> {
        for _ in 0..160 {
            if let Some(frame) = player.latest_frame() {
                if frame.generation > after {
                    return Some(frame);
                }
            }
            thread::sleep(Duration::from_millis(50));
        }
        None
    }

    #[test]
    fn carga_libmpv_si_esta_instalada() {
        // En el entorno de desarrollo libmpv está disponible; en una máquina
        // sin libmpv este test se saltea para no romper el build.
        if std::env::var("RUSTY_TEST_LIBMPV").is_err() {
            return;
        }
        let player = EmbeddedPlayer::new();
        assert!(
            player.init_error().is_none(),
            "libmpv: {:?}",
            player.init_error()
        );
    }
}
