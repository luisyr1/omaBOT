use std::io;
use std::thread;
use std::time::Duration;

const MAX_ATTEMPTS: usize = 10;
const RETRY_DELAY: Duration = Duration::from_millis(20);

pub fn retry_executable_file_busy<T>(operation: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    retry_executable_file_busy_with(operation, thread::sleep)
}

fn retry_executable_file_busy_with<T>(
    mut operation: impl FnMut() -> io::Result<T>,
    mut wait: impl FnMut(Duration),
) -> io::Result<T> {
    for attempt in 1..=MAX_ATTEMPTS {
        match operation() {
            Err(error)
                if error.kind() == io::ErrorKind::ExecutableFileBusy && attempt < MAX_ATTEMPTS =>
            {
                wait(RETRY_DELAY);
            }
            result => return result,
        }
    }
    unreachable!("el bucle siempre devuelve el resultado del último intento")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reintenta_solo_etxtbsy_hasta_un_maximo_de_diez_intentos() {
        let attempts = std::cell::Cell::new(0);
        let waits = std::cell::Cell::new(0);
        let result: io::Result<()> = retry_executable_file_busy_with(
            || {
                attempts.set(attempts.get() + 1);
                Err(io::Error::from(io::ErrorKind::ExecutableFileBusy))
            },
            |delay| {
                assert_eq!(delay, RETRY_DELAY);
                waits.set(waits.get() + 1);
            },
        );

        assert_eq!(
            result.unwrap_err().kind(),
            io::ErrorKind::ExecutableFileBusy
        );
        assert_eq!(attempts.get(), MAX_ATTEMPTS);
        assert_eq!(waits.get(), MAX_ATTEMPTS - 1);
    }

    #[test]
    fn no_reintenta_otros_errores_y_devuelve_el_primer_exito() {
        let attempts = std::cell::Cell::new(0);
        let result = retry_executable_file_busy_with(
            || {
                attempts.set(attempts.get() + 1);
                if attempts.get() == 1 {
                    Err(io::Error::from(io::ErrorKind::PermissionDenied))
                } else {
                    Ok("lanzado")
                }
            },
            |_| panic!("no debe esperar"),
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(attempts.get(), 1);

        let attempts = std::cell::Cell::new(0);
        let result = retry_executable_file_busy_with(
            || {
                attempts.set(attempts.get() + 1);
                if attempts.get() < 3 {
                    Err(io::Error::from(io::ErrorKind::ExecutableFileBusy))
                } else {
                    Ok("lanzado")
                }
            },
            |_| {},
        );
        assert_eq!(result.unwrap(), "lanzado");
        assert_eq!(attempts.get(), 3);
    }
}
