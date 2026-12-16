//! Transporte local asíncrono entre omabotd, la app y sus clientes (#163).
//!
//! [`LocalListener`] y [`LocalStream`] dicen qué tiene que dar cada plataforma; [`Listener`],
//! [`Stream`] y [`Peer`] son los de esta. Hoy solo hay sockets Unix.
//!
//! El transporte no decide a quién se atiende: entrega la identidad del par que da el sistema
//! y quien escucha la comprueba. Tampoco sabe del protocolo: los límites de línea y el cierre
//! son de quien lo usa.

use std::future::Future;
use std::io;
use std::path::Path;

use tokio::io::{AsyncRead, AsyncWrite};

#[cfg(unix)]
mod unix;
#[cfg(unix)]
pub use unix::{Listener, Peer, ProcessHandle, StaleSocket, Stream};

/// Extremo que escucha.
pub trait LocalListener: Sized + Send + Sync {
    type Stream: LocalStream;

    /// Escucha en `path`, accesible solo para el usuario. Falla si `path` ya existe: quitar uno
    /// huérfano es cosa de quien llama, que sabe si sigue en uso. Si no queda restringido, falla
    /// sin haber llegado a escuchar y quita lo que haya creado. Necesita el contexto de un runtime de Tokio.
    fn bind(path: &Path) -> io::Result<Self>;

    /// Siguiente conexión. Se puede cancelar sin perder ninguna.
    fn accept(&self) -> impl Future<Output = io::Result<Self::Stream>> + Send;
}

/// Una conexión, en cualquiera de los dos extremos.
pub trait LocalStream: Sized + Send {
    /// Quién está al otro lado, tal como lo cuenta esta plataforma.
    type Peer;
    type Reader: AsyncRead + Unpin + Send + 'static;
    type Writer: AsyncWrite + Unpin + Send + 'static;

    fn connect(path: &Path) -> impl Future<Output = io::Result<Self>> + Send;

    /// Identidad del par. Es síncrona para poder leerla nada más aceptar, antes de ceder la
    /// tarea. Cada plataforma tiene que dar la suya: no hay una por defecto, y si no se puede
    /// saber quién es, es un error y no un par cualquiera.
    fn peer(&self) -> io::Result<Self::Peer>;

    fn into_split(self) -> (Self::Reader, Self::Writer);
}
