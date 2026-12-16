//! Política de reintentos HTTP. No se vuelve a enviar una petición tras abrir el SSE.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use reqwest::{RequestBuilder, Response, StatusCode, header::RETRY_AFTER};
use serde_json::Value;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, mpsc};
use tokio::time::{sleep, timeout};

use crate::{EngineError, EngineEvent};

const INTENTOS: u32 = 4;
const ESPERA_MAXIMA: Duration = Duration::from_secs(30);
const MAX_ERROR_BYTES: usize = 8192;
const LIMITE_ENV: &str = "OMABOT_ENGINE_MAX_CONCURRENT";

type Semaforos = Mutex<HashMap<&'static str, Arc<Semaphore>>>;
static SEMAFOROS: OnceLock<Semaforos> = OnceLock::new();
static LIMITE: OnceLock<usize> = OnceLock::new();

pub(crate) fn limite_compartido(id: &'static str) -> Result<Arc<Semaphore>, EngineError> {
    let limite = match LIMITE.get() {
        Some(&limite) => limite,
        None => {
            let limite = match std::env::var(LIMITE_ENV) {
                Ok(valor) => valor
                    .parse::<usize>()
                    .ok()
                    .filter(|n| (1..=64).contains(n))
                    .ok_or_else(config_invalida)?,
                Err(std::env::VarError::NotPresent) => 4,
                Err(std::env::VarError::NotUnicode(_)) => return Err(config_invalida()),
            };
            *LIMITE.get_or_init(|| limite)
        }
    };
    limite_por_motor(SEMAFOROS.get_or_init(Mutex::default), id, limite)
}

fn config_invalida() -> EngineError {
    EngineError::InvalidConfig(format!("{LIMITE_ENV} debe ser un entero entre 1 y 64"))
}

fn limite_por_motor(
    semaforos: &Semaforos,
    id: &'static str,
    limite: usize,
) -> Result<Arc<Semaphore>, EngineError> {
    let mut semaforos = semaforos
        .lock()
        .map_err(|_| EngineError::Unavailable("no se pudo acceder a la cola de motores".into()))?;
    Ok(semaforos
        .entry(id)
        .or_insert_with(|| Arc::new(Semaphore::new(limite)))
        .clone())
}

pub(crate) async fn reservar(
    semaforo: Arc<Semaphore>,
    priority: bool,
) -> Result<Option<OwnedSemaphorePermit>, String> {
    if priority {
        return Ok(None);
    }
    semaforo
        .acquire_owned()
        .await
        .map(Some)
        .map_err(|_| "la cola del motor está cerrada".to_owned())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Clase {
    Frecuencia,
    Cuota,
    Facturacion,
    Autenticacion,
    Transitorio,
    Permanente,
}

impl Clase {
    fn mensaje(self) -> &'static str {
        match self {
            Self::Frecuencia => {
                "la API limitó temporalmente las peticiones; espera un momento y vuelve a intentarlo"
            }
            Self::Cuota => {
                "se agotó la cuota de la API; revisa el uso y la facturación de la cuenta o espera a que se restablezca el límite"
            }
            Self::Facturacion => {
                "la API requiere atención de facturación; revisa el método de pago y el saldo de la cuenta"
            }
            Self::Autenticacion => {
                "la API rechazó las credenciales o los permisos; comprueba la clave API en los ajustes del motor"
            }
            Self::Transitorio => {
                "la API no pudo atender la petición temporalmente; comprueba la conexión e inténtalo de nuevo"
            }
            Self::Permanente => {
                "la API rechazó la petición; comprueba el modelo y los parámetros configurados"
            }
        }
    }
}

fn clasificar(estado: StatusCode) -> Clase {
    match estado.as_u16() {
        429 => Clase::Frecuencia,
        402 => Clase::Facturacion,
        401 | 403 => Clase::Autenticacion,
        408 | 500..=599 => Clase::Transitorio,
        _ => Clase::Permanente,
    }
}

/// Principio del cuerpo de un rechazo (como mucho `MAX_ERROR_BYTES`), con plazo.
async fn leer_cuerpo(mut respuesta: Response) -> Option<String> {
    let lectura = async {
        let mut bytes = Vec::new();
        while let Some(trozo) = respuesta.chunk().await.ok()? {
            let cabe = MAX_ERROR_BYTES.saturating_sub(bytes.len());
            bytes.extend_from_slice(&trozo[..trozo.len().min(cabe)]);
            if bytes.len() >= MAX_ERROR_BYTES {
                break;
            }
        }
        Some(String::from_utf8_lossy(&bytes).into_owned())
    };
    timeout(Duration::from_secs(2), lectura)
        .await
        .ok()
        .flatten()
}

// Un 429 no basta para distinguir cuota y frecuencia. Tampoco se debe
// convertir una respuesta contradictoria en una autorización para el relevo.
fn clase_429(valor: &Value) -> Clase {
    let error = &valor["error"];
    let codes = [error["code"].as_str(), error["type"].as_str()];
    if codes.contains(&Some("billing_hard_limit_reached")) {
        return Clase::Facturacion;
    }
    if codes
        .into_iter()
        .flatten()
        .any(|code| matches!(code, "insufficient_quota" | "usage_limit_reached"))
    {
        let lower = error.to_string().to_lowercase();
        if !crate::limits::excludes_quota(&lower) {
            return Clase::Cuota;
        }
        // No repetir automáticamente un rechazo contradictorio.
        return Clase::Permanente;
    }
    if codes.contains(&Some("quota_exceeded")) {
        return Clase::Permanente;
    }
    Clase::Frecuencia
}

async fn respuesta_429(mut respuesta: Response) -> Clase {
    let lectura = async {
        let mut bytes = Vec::new();
        while let Some(trozo) = respuesta.chunk().await.ok()? {
            if bytes.len().saturating_add(trozo.len()) > MAX_ERROR_BYTES {
                return None;
            }
            bytes.extend_from_slice(&trozo);
        }
        let valor = serde_json::from_slice::<Value>(&bytes).ok()?;
        Some(clase_429(&valor))
    };
    timeout(Duration::from_secs(2), lectura)
        .await
        .ok()
        .flatten()
        .unwrap_or(Clase::Frecuencia)
}

/// Fallo de [`enviar`]: el mensaje para el turno y el estado HTTP, si llegó respuesta.
pub(crate) struct Fallo {
    pub message: String,
    pub status: Option<StatusCode>,
    /// Principio del cuerpo de un rechazo 4xx permanente (para saber qué parámetro no
    /// admite el servidor). No va al mensaje del turno.
    pub body: Option<String>,
}

impl Fallo {
    /// La API rechazó la petición por el esfuerzo de razonamiento (#370): un 4xx permanente
    /// cuyo cuerpo habla de `reasoning_effort` (o de razonamiento).
    pub(crate) fn rejects_effort(&self) -> bool {
        self.rejected_request()
            && self
                .body
                .as_deref()
                .is_some_and(|b| b.to_lowercase().contains("reasoning"))
    }

    /// La API rechazó esta petición en concreto (4xx que no es de límites ni credenciales):
    /// p. ej. un modelo sin visión que no acepta imágenes.
    pub(crate) fn rejected_request(&self) -> bool {
        self.status.is_some_and(|status| {
            status.is_client_error() && clasificar(status) == Clase::Permanente
        })
    }
}

/// Envía la petición con reintentos. Un 429 de frecuencia (o un 503) se repite con espera
/// exponencial y respetando `Retry-After`, como mucho [`INTENTOS`] veces y sin esperar más de
/// [`ESPERA_MAXIMA`] seguidos; cada espera se anuncia con [`EngineEvent::RateLimited`]. Una
/// cuota agotada no se repite: se anuncia con [`EngineEvent::UsageLimited`] (con la hora del
/// reinicio si llega `Retry-After`) y el turno termina con error.
pub(crate) async fn enviar(
    peticion: RequestBuilder,
    eventos: &mpsc::Sender<EngineEvent>,
) -> Result<Response, Fallo> {
    let cancelado = || Fallo {
        message: "turno cancelado".to_owned(),
        status: None,
        body: None,
    };
    let mut intento = 0;
    loop {
        intento += 1;
        let preparada = peticion.try_clone().ok_or_else(|| Fallo {
            message: "no se pudo preparar la petición de la API".to_owned(),
            status: None,
            body: None,
        })?;
        let mut cuerpo = None;
        let (clase, estado, indicada, repetir) = match preparada.send().await {
            Ok(respuesta) if respuesta.status().is_success() => return Ok(respuesta),
            Ok(respuesta) => {
                let estado = respuesta.status();
                let indicada = respuesta
                    .headers()
                    .get(RETRY_AFTER)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| retry_after(v, SystemTime::now()));
                let clase = if estado == StatusCode::TOO_MANY_REQUESTS {
                    respuesta_429(respuesta).await
                } else {
                    if estado.is_client_error() {
                        cuerpo = leer_cuerpo(respuesta).await;
                    }
                    clasificar(estado)
                };
                // No se repiten rechazos ambiguos como HTTP 500/504: el servidor
                // pudo haber procesado la petición sin entregar una respuesta.
                let repetir =
                    clase == Clase::Frecuencia || estado == StatusCode::SERVICE_UNAVAILABLE;
                (clase, Some(estado), indicada, repetir)
            }
            Err(error) => {
                // Solo la fase de conexión permite saber que no se entregó
                // el POST. No se repite un problema de transporte ambiguo.
                (Clase::Transitorio, None, None, error.is_connect())
            }
        };
        let descripcion = estado.map_or_else(
            || clase.mensaje().to_owned(),
            |codigo| format!("{} (HTTP {})", clase.mensaje(), codigo.as_u16()),
        );
        let espera =
            Duration::from_millis(250 * 2_u64.pow(intento - 1)).max(indicada.unwrap_or_default());
        let reintenta = repetir && intento < INTENTOS && espera <= ESPERA_MAXIMA;
        let aviso = match clase {
            Clase::Frecuencia => Some(EngineEvent::RateLimited {
                retry_in_ms: reintenta.then(|| millis(espera)),
                detail: descripcion.clone(),
            }),
            Clase::Cuota => Some(EngineEvent::UsageLimited {
                resets_at_ms: indicada.map(|d| millis(d).saturating_add(crate::limits::now_ms())),
                detail: descripcion.clone(),
            }),
            _ => None,
        };
        if let Some(aviso) = aviso {
            eventos.send(aviso).await.map_err(|_| cancelado())?;
        }
        if !reintenta {
            return Err(Fallo {
                message: descripcion,
                status: estado,
                body: cuerpo,
            });
        }
        sleep(espera).await;
    }
}

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

fn retry_after(valor: &str, ahora: SystemTime) -> Option<Duration> {
    let valor = valor.trim();
    if !valor.is_empty() && valor.bytes().all(|byte| byte.is_ascii_digit()) {
        // Un entero fuera de rango también exige no reintentar antes de tiempo.
        return Some(Duration::from_secs(valor.parse().unwrap_or(u64::MAX)));
    }
    let mut partes = valor.split_ascii_whitespace();
    let dia_semana = partes.next()?;
    if !matches!(
        dia_semana,
        "Mon," | "Tue," | "Wed," | "Thu," | "Fri," | "Sat," | "Sun,"
    ) {
        return None;
    }
    let dia = partes.next()?.parse::<u64>().ok()?;
    let nombre_mes = partes.next()?;
    let mes = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ]
    .iter()
    .position(|mes| *mes == nombre_mes)?;
    let ano = partes.next()?.parse::<u64>().ok()?;
    let mut reloj = partes.next()?.split(':');
    let horas = reloj.next()?.parse::<u64>().ok()?;
    let minutos = reloj.next()?.parse::<u64>().ok()?;
    let segundos = reloj.next()?.parse::<u64>().ok()?;
    if partes.next() != Some("GMT")
        || partes.next().is_some()
        || reloj.next().is_some()
        || !(1601..=9999).contains(&ano)
        || horas > 23
        || minutos > 59
        || segundos > 59
    {
        return None;
    }
    let bisiesto =
        |ano: u64| ano.is_multiple_of(4) && (!ano.is_multiple_of(100) || ano.is_multiple_of(400));
    let duraciones = [
        31,
        28 + u64::from(bisiesto(ano)),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=duraciones[mes]).contains(&dia) {
        return None;
    }
    if ano < 1970 {
        return Some(Duration::ZERO);
    }
    let dias = (1970..ano)
        .map(|ano| 365 + u64::from(bisiesto(ano)))
        .sum::<u64>()
        + duraciones[..mes].iter().sum::<u64>()
        + dia
        - 1;
    let segundos = dias * 86400 + horas * 3600 + minutos * 60 + segundos;
    let fecha = UNIX_EPOCH.checked_add(Duration::from_secs(segundos))?;
    Some(fecha.duration_since(ahora).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_una_cuota_explicita_produce_un_limite_de_uso() {
        use serde_json::json;
        assert!(clasificar(StatusCode::PAYMENT_REQUIRED) == Clase::Facturacion);
        for code in ["insufficient_quota", "usage_limit_reached"] {
            assert!(clase_429(&json!({"error":{"code":code}})) == Clase::Cuota);
            assert!(
                clase_429(&json!({"error":{"code":code,"type":"rate_limit_error"}}))
                    != Clase::Cuota
            );
        }
        for code in [
            "RESOURCE_EXHAUSTED",
            "quota_exceeded",
            "billing_hard_limit_reached",
        ] {
            assert!(clase_429(&json!({"error":{"type":code}})) != Clase::Cuota);
        }
    }

    #[test]
    fn respeta_segundos_y_fecha_de_retry_after() {
        assert_eq!(retry_after("12", UNIX_EPOCH), Some(Duration::from_secs(12)),);
        let ahora = UNIX_EPOCH + Duration::from_secs(60);
        assert_eq!(
            retry_after("Thu, 01 Jan 1970 00:01:05 GMT", ahora),
            Some(Duration::from_secs(5)),
        );
        assert_eq!(
            retry_after("Thu, 01 Jan 1970 00:00:00 GMT", ahora),
            Some(Duration::ZERO),
        );
        assert_eq!(retry_after("Wed, 29 Feb 2023 00:00:00 GMT", ahora), None);
        assert_eq!(
            retry_after("18446744073709551616", ahora),
            Some(Duration::from_secs(u64::MAX)),
        );
    }

    #[test]
    fn cola_compartida_por_identificador_y_separada_entre_motores() {
        let registro = Semaforos::default();
        let a = limite_por_motor(&registro, "primero", 2).unwrap();
        let b = limite_por_motor(&registro, "primero", 2).unwrap();
        let c = limite_por_motor(&registro, "segundo", 2).unwrap();
        assert!(Arc::ptr_eq(&a, &b));
        assert!(!Arc::ptr_eq(&b, &c));
        assert_eq!(b.available_permits(), 2);
    }

    #[tokio::test]
    async fn priority_turn_uses_reserved_capacity_when_transport_is_full() {
        let semaphore = Arc::new(Semaphore::new(1));
        let held = reservar(semaphore.clone(), false).await.unwrap().unwrap();
        assert!(
            tokio::time::timeout(
                Duration::from_millis(20),
                reservar(semaphore.clone(), false)
            )
            .await
            .is_err()
        );
        assert!(
            tokio::time::timeout(Duration::from_secs(1), reservar(semaphore.clone(), true))
                .await
                .unwrap()
                .unwrap()
                .is_none()
        );
        assert_eq!(semaphore.available_permits(), 0);
        drop(held);
    }
}
