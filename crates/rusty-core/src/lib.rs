//! Núcleo del port: modelos de dominio y protocolos de contenido.
//!
//! Este crate no hace I/O: recibe texto o JSON y devuelve modelos. Eso permite
//! testear los protocolos (M3U, Xtream) sin red ni base de datos.

pub mod error;
pub mod headers;
pub mod m3u;
pub mod model;
pub mod xtream;

pub use error::{Error, Result};
pub use model::{
    Category, Episode, MediaType, MovieInfo, Playlist, Progress, Series, SeriesInfo, Stream,
};
