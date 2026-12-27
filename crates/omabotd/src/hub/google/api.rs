//! Lectura de Google Calendar: qué calendarios tiene a la vista la persona y sus eventos de hoy.
//! Se pide lo justo (`fields`), sin descripciones ni direcciones de los invitados, y no se guarda.

use futures_util::{StreamExt, stream};
use jiff::{Timestamp, tz::TimeZone};
use omabot_proto::google::{GoogleAgenda, GoogleProblem as Problem};
use omabot_store::ConnectionState;
use reqwest::Url;
use serde::{Deserialize, de::DeserializeOwned};

use super::{Failure, agenda, oauth};
use crate::hub::Hub;

const MAX_CALENDARS: usize = 25;
const MAX_PAGES: usize = 4;
const AT_ONCE: usize = 4;
const MAX_REPLY: usize = 4 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page<T> {
    #[serde(default = "Vec::new")]
    items: Vec<T>,
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Calendar {
    id: String,
    summary: Option<String>,
    summary_override: Option<String>,
    #[serde(default)]
    primary: bool,
    #[serde(default)]
    selected: bool,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    deleted: bool,
}

/// Rechazo de la API. `Skip`: es de ese calendario, no de la cuenta.
enum Refused {
    Skip,
    Whole(Failure),
}

impl<T: Into<Failure>> From<T> for Refused {
    fn from(failure: T) -> Self {
        Self::Whole(failure.into())
    }
}

#[derive(Deserialize)]
struct ErrorReply {
    error: ErrorBody,
}

#[derive(Deserialize)]
struct ErrorBody {
    #[serde(default)]
    errors: Vec<Reason>,
    #[serde(default)]
    details: Vec<Reason>,
}

#[derive(Deserialize)]
struct Reason {
    #[serde(default)]
    reason: String,
}

fn refused(status: u16, data: &[u8]) -> Refused {
    let reasons: Vec<String> = serde_json::from_slice::<ErrorReply>(data)
        .map(|reply| {
            let ErrorBody { errors, details } = reply.error;
            errors
                .into_iter()
                .chain(details)
                .map(|r| r.reason)
                .collect()
        })
        .unwrap_or_default();
    let has = |names: &[&str]| reasons.iter().any(|r| names.contains(&r.as_str()));
    match status {
        429 => Problem::RateLimited.into(),
        403 if has(&[
            "rateLimitExceeded",
            "userRateLimitExceeded",
            "quotaExceeded",
        ]) =>
        {
            Problem::RateLimited.into()
        }
        403 if has(&["accessNotConfigured", "SERVICE_DISABLED"]) => Problem::ApiDisabled.into(),
        403 if has(&["insufficientPermissions", "ACCESS_TOKEN_SCOPE_INSUFFICIENT"]) => {
            Problem::ScopeMissing.into()
        }
        403 | 404 | 410 => Refused::Skip,
        _ => Problem::Unavailable.into(),
    }
}

impl Hub {
    pub(super) async fn google_agenda(&self) -> Result<GoogleAgenda, Failure> {
        self.google_agenda_at(Timestamp::now(), &TimeZone::system())
            .await
    }

    pub(super) async fn google_agenda_at(
        &self,
        now: Timestamp,
        zone: &TimeZone,
    ) -> Result<GoogleAgenda, Failure> {
        // Antes de salir a la red: sin confirmar no se pide nada a Google.
        let asked = self.google_confirmed()?;
        let day = agenda::Day::of(now, zone).ok_or(Problem::Local)?;
        let calendars = self.google_calendars().await?;
        let reads: Vec<_> = calendars
            .iter()
            .map(|calendar| self.google_events(calendar, &day))
            .collect();
        let mut answers = stream::iter(reads)
            .buffered(AT_ONCE)
            .collect::<Vec<_>>()
            .await
            .into_iter();
        let mut events = Vec::new();
        let mut unread = 0;
        for calendar in &calendars {
            match answers.next() {
                Some(Ok(found)) => {
                    let name = calendar
                        .summary_override
                        .as_ref()
                        .or(calendar.summary.as_ref());
                    let name = agenda::plain(name.map_or("", String::as_str)).unwrap_or_default();
                    events.extend(found.into_iter().filter_map(|e| day.event(e, &name)));
                }
                Some(Err(Refused::Whole(failure))) => return Err(failure),
                Some(Err(Refused::Skip)) | None => unread += 1,
            }
        }
        // Si mientras tanto se desconectó o se cambió de cuenta, lo leído ya no se enseña.
        if self.google_confirmed()?.id != asked.id {
            return Err(Problem::NotConnected.into());
        }
        Ok(day.agenda(events, unread))
    }

    /// Los que la persona tiene marcados en Google Calendar, el principal delante.
    async fn google_calendars(&self) -> Result<Vec<Calendar>, Failure> {
        let mut url = self.google_url(&["users", "me", "calendarList"])?;
        url.query_pairs_mut()
            .append_pair("maxResults", "250")
            .append_pair(
                "fields",
                "nextPageToken,items(id,summary,summaryOverride,primary,selected,hidden,deleted)",
            );
        let all: Vec<Calendar> = self
            .google_pages(url)
            .await
            .map_err(|refused| match refused {
                Refused::Whole(failure) => failure,
                Refused::Skip => Problem::Unavailable.into(),
            })?;
        let mut shown: Vec<_> = all
            .into_iter()
            .filter(|c| !c.deleted && (c.primary || (c.selected && !c.hidden)))
            .collect();
        shown.sort_by_key(|c| !c.primary);
        shown.truncate(MAX_CALENDARS);
        Ok(shown)
    }

    async fn google_events(
        &self,
        calendar: &Calendar,
        day: &agenda::Day,
    ) -> Result<Vec<agenda::Event>, Refused> {
        let mut url = self.google_url(&["calendars", &calendar.id, "events"])?;
        let (from, to) = day.window();
        url.query_pairs_mut()
            .append_pair("timeMin", &from)
            .append_pair("timeMax", &to)
            // Google despliega las repeticiones y quita las que se cancelaron.
            .append_pair("singleEvents", "true")
            .append_pair("orderBy", "startTime")
            .append_pair("maxResults", "250")
            .append_pair(
                "fields",
                "nextPageToken,items(iCalUID,status,summary,location,start,end,eventType,\
                 attendees(self,resource,responseStatus))",
            );
        self.google_pages(url).await
    }

    fn google_url(&self, path: &[&str]) -> Result<Url, Failure> {
        let mut url = Url::parse(&self.google.endpoints().calendar).map_err(|_| Problem::Local)?;
        // Cada tramo va codificado: un identificador con `/` o `#` no cambia la ruta.
        url.path_segments_mut()
            .map_err(|()| Problem::Local)?
            .extend(path);
        Ok(url)
    }

    async fn google_pages<T: DeserializeOwned>(&self, url: Url) -> Result<Vec<T>, Refused> {
        let mut all = Vec::new();
        let mut next: Option<String> = None;
        for _ in 0..MAX_PAGES {
            let mut url = url.clone();
            if let Some(token) = &next {
                url.query_pairs_mut().append_pair("pageToken", token);
            }
            let page: Page<T> = self.google_get(url).await?;
            all.extend(page.items);
            next = page.next_page_token;
            if next.is_none() {
                break;
            }
        }
        Ok(all)
    }

    async fn google_get<T: DeserializeOwned>(&self, url: Url) -> Result<T, Refused> {
        let mut token = self.google_token(None).await?;
        for retry in [true, false] {
            let reply = self
                .google
                .http()?
                .get(url.clone())
                .bearer_auth(token.expose())
                .send()
                .await
                .map_err(|e| oauth::network_problem(&e))?;
            let status = reply.status();
            let data = oauth::body(reply, MAX_REPLY).await?;
            if status.is_success() {
                return serde_json::from_slice(&data).map_err(|_| Problem::Unavailable.into());
            }
            if status.as_u16() != 401 {
                return Err(refused(status.as_u16(), &data));
            }
            // Una sola renovación. Si Google tampoco acepta el nuevo, hay que volver a conectar.
            if retry {
                token = self.google_token(Some(&token)).await?;
            }
        }
        if let Some(connection) = self.google_connection()? {
            self.google_expired(&connection.credential_ref, ConnectionState::NeedsReconnect);
        }
        Err(Problem::NeedsReconnect.into())
    }
}
