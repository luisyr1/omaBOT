//! Conexión síncrona a un socket local de omaBOT (el del daemon o el de la app), para los
//! clientes sin Tokio: la CLI, el puente MCP y el paso de enlaces a la app (#163).
//!
//! La asíncrona, con la escucha y la identidad del par, está en el crate `omabot-transport`.
//! Hoy solo hay sockets Unix.

use std::io::{self, Read, Write};
use std::path::Path;
use std::time::Duration;

#[cfg(unix)]
use std::os::unix::net::UnixStream as Inner;

/// Conexión abierta, con lo que cada plataforma tiene que dar.
#[derive(Debug)]
pub struct LocalStream(Inner);

impl LocalStream {
    pub fn connect(path: &Path) -> io::Result<Self> {
        Inner::connect(path).map(Self)
    }

    /// Dos extremos ya conectados entre sí, sin ruta. Para pruebas.
    pub fn pair() -> io::Result<(Self, Self)> {
        Inner::pair().map(|(a, b)| (Self(a), Self(b)))
    }

    /// Otro manejador de la misma conexión, para leer y escribir por separado.
    pub fn try_clone(&self) -> io::Result<Self> {
        self.0.try_clone().map(Self)
    }

    /// Plazo de cada lectura; `None`, sin plazo. Vale para todos los manejadores.
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.set_read_timeout(timeout)
    }

    /// Plazo de cada escritura; `None`, sin plazo. Vale para todos los manejadores.
    pub fn set_write_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.0.set_write_timeout(timeout)
    }
}

impl Read for LocalStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for LocalStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// Para esperar con `poll` junto a otros descriptores.
#[cfg(unix)]
impl std::os::fd::AsRawFd for LocalStream {
    fn as_raw_fd(&self) -> std::os::fd::RawFd {
        self.0.as_raw_fd()
    }
}
