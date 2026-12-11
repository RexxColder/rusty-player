# Rusty Player

Reproductor de listas **M3U/M3U8** y **Xtream Codes** para Linux y Windows.
Reimplementación propia en Rust + egui, sin código, assets ni marca del original.

![Rusty Player](docs/rusty-player.png)

## Qué tiene

- **Primer arranque**: pide una lista M3U o Xtream (`get.php` / `player_api.php`).
- **3 modos**: TV en vivo, Películas y Series, con búsqueda, filtros, favoritos e
  historial.
- **Icono propio**: logo de Rusty en el título y la taskbar de Linux y Windows
  (`app_id` para Wayland y `.ico` embebido en el exe).
- **Historial + resume**: guarda el progreso de películas y episodios y muestra
  “Continuar viendo”.
- **Auto-next**: al terminar un capítulo espera 5 segundos y carga el siguiente;
  si terminó la temporada, salta al primer capítulo de la temporada siguiente.
- **Barra de progreso interactiva**: click o arrastre para ir a ese tiempo, con
  tooltip del tiempo. Los saltos **-10 / +10** funcionan en películas y series.
- **Video embebido con libmpv**: render por software dentro de la ventana, sin
  abrir un mpv externo. Cambiar de canal es `loadfile replace` sobre el mismo
  handle, así que no se cierra el reproductor.
- **Mini-player**: flotante abajo a la derecha, movible, redimensionable, con pin
  “Fijado”. El botón al lado del volumen lo **desprende a una ventana PiP**
  separada (`Rusty Player · mini`) con Abrir/Detener.
- **Fullscreen sin bordes**: video de borde a borde, controles en bandas
  difuminadas, **click simple** para mostrar/ocultar el marco, doble click para
  entrar/salir.
- **Lista de canales en fullscreen** (solo TV en vivo): botón “Canales” abajo a
  la derecha, panel desplegable desde la derecha con buscador y cambio de canal.
- **Películas y series**: ficha con descripción vía `get_vod_info`; temporadas y
  episodios vía `get_series_info`; reintentos silenciosos ante 404/rate-limit.
  Los episodios se reproducen por `get_episode_links` y las películas por
  `get_vod_links`, ambos con el resolvedor de DoodStream (y mirrors), no por el
  generador de sesiones del vivo.
- **Paginación**: las grillas muestran 60 ítems y “Mostrar más” para no cargar
  miles de tarjetas/imágenes de golpe.

## Compatibilidad

- Listas **M3U/M3U8** y paneles **Xtream Codes** (`player_api.php`).
- Probado con el tipo de servidor M3U que usa **Magma Player** (TV en vivo,
  películas y series).
- No está afiliado a Magma Player ni incluye su código, assets, APK, datos o
  credenciales.

## Créditos

- **Rusty Player**: reimplementación propia en Rust + egui.
- **Reproducción**: libmpv / mpv (GPLv2+).
- **Interfaz**: egui / eframe (MIT OR Apache-2.0).
- **Datos**: SQLite / rusqlite.
- **Red**: ureq y libcurl.
- Gracias a la comunidad de Rust y a los proyectos open source.

## Compilar

Necesitás Rust estable, **libmpv** (`mpv` en Arch, `libmpv` en Debian/Ubuntu)
y **libcurl** (para resolver los servidores externos de episodios). En Linux
también hacen falta las dependencias de egui/winit (Wayland o X11 + OpenGL).

```bash
cargo test                 # 51 tests + 4 pruebas reales ignoradas
cargo build --release -p rusty-app
./target/release/rusty-player

# abrir directo un episodio (serie:temporada:episodio)
./target/release/rusty-player --play-episode 4616:1:1
```

En Windows, el zip de **Releases** incluye `rusty-player.exe` y
`libmpv-2.dll`; descomprimí todo en la misma carpeta y ejecutá el exe. También
se puede compilar con `cargo build --release --target x86_64-pc-windows-gnu`.
La versión Windows se prueba bajo **Wine/Proton**.

## Estructura

```
crates/rusty-core    modelos, M3U, Xtream (sin I/O)
crates/rusty-store   SQLite (rusqlite)
crates/rusty-player  motor embebido libmpv (render API SW)
crates/rusty-app     UI egui/eframe (binario rusty-player)
```

## AppImage

El AppImage se publica en **Releases**. Requiere `libmpv` del sistema; no
incluye el APK, datos ni credenciales de ningún panel.

## Menú de aplicaciones (Linux)

```bash
cargo build --release -p rusty-app
./packaging/install-user.sh
```

El script copia el binario a `~/.local/bin/rusty-player`, el ícono a
`~/.local/share/icons` y el `.desktop` a `~/.local/share/applications`, y
refresca el menú de KDE/GNOME.

## Notas

- Probado en Linux/KDE Wayland. Windows no está verificado.
- El always-on-top de la ventana PiP funciona en X11/Windows; en Wayland winit lo
  ignora y hay que fijarla con “Mantener arriba” del compositor.
- La reproducción embebida usa el render API por software de libmpv.
- No incluye telemetría, anuncios ni premium.

## Licencia

El código es **MIT OR Apache-2.0**. libmpv es GPLv2+; al distribuirlo enlazado o
cargado, revisá las obligaciones de licencia correspondientes. GStreamer/ffmpeg
LGPL son alternativas si necesitás un producto cerrado.
