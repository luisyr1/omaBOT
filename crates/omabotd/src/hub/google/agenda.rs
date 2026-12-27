//! Qué cae hoy, en la zona de este equipo. Sin red: recibe eventos de Google y los coloca.
//!
//! Los de todo el día son fechas sin hora ni zona y se comparan como fechas. Los demás son
//! instantes: `[inicio, fin)` contra `[medianoche, medianoche siguiente)`.

use jiff::{Timestamp, civil::Date, tz::TimeZone};
use omabot_proto::google::{AgendaEvent, GoogleAgenda};
use serde::Deserialize;

const MAX_EVENTS: usize = 50;
const MAX_TEXT: usize = 200;

#[derive(Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Event {
    #[serde(rename = "iCalUID")]
    uid: String,
    status: String,
    summary: String,
    location: String,
    start: When,
    end: When,
    event_type: String,
    attendees: Vec<Guest>,
}

#[derive(Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
struct When {
    date: Option<String>,
    date_time: Option<String>,
}

#[derive(Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase", default)]
struct Guest {
    #[serde(rename = "self")]
    me: bool,
    /// Una sala, no una persona.
    resource: bool,
    response_status: String,
}

pub(super) struct Placed {
    uid: String,
    event: AgendaEvent,
}

pub(super) struct Day {
    date: Date,
    zone: TimeZone,
    start: Timestamp,
    end: Timestamp,
}

/// Texto ajeno en una línea y con tope. Lo que no se ve lo marca la pantalla.
pub(super) fn plain(text: &str) -> Option<String> {
    let mut out = String::new();
    let words = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty());
    for word in words {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        if out.chars().count() > MAX_TEXT {
            return Some(out.chars().take(MAX_TEXT).chain(['…']).collect());
        }
    }
    (!out.is_empty()).then_some(out)
}

impl Day {
    pub(super) fn of(now: Timestamp, zone: &TimeZone) -> Option<Self> {
        let date = zone.to_datetime(now).date();
        // Donde el cambio de hora se come la medianoche, el día empieza en su primer instante.
        let first = |date: Date| zone.to_timestamp(date.at(0, 0, 0, 0)).ok();
        Some(Self {
            date,
            zone: zone.clone(),
            start: first(date)?,
            end: first(date.tomorrow().ok()?)?,
        })
    }

    /// Un día más por cada lado: Google filtra los de todo el día en la zona del calendario, que
    /// puede no ser la de aquí. Lo que sobra lo quita [`Day::event`].
    pub(super) fn window(&self) -> (String, String) {
        let day = jiff::SignedDuration::from_hours(24);
        let from = self.start.checked_sub(day).unwrap_or(self.start);
        let to = self.end.checked_add(day).unwrap_or(self.end);
        (from.to_string(), to.to_string())
    }

    /// El evento tal como se ve hoy, o `None` si no es de hoy, se canceló o no se entiende.
    pub(super) fn event(&self, event: Event, calendar: &str) -> Option<Placed> {
        // «Trabajo desde casa» no es una cita.
        if event.status == "cancelled" || event.event_type == "workingLocation" {
            return None;
        }
        let (start, end, all_day) = if let Some(date) = &event.start.date {
            let start: Date = date.parse().ok()?;
            let end = event.end.date.as_ref().and_then(|d| d.parse::<Date>().ok());
            // El último día no entra. Sin él, o si no cuadra, dura uno.
            if self.date < start
                || end
                    .filter(|end| *end > start)
                    .map_or(self.date > start, |end| self.date >= end)
            {
                return None;
            }
            (self.start, self.end, true)
        } else {
            let start: Timestamp = event.start.date_time.as_ref()?.parse().ok()?;
            let end = event.end.date_time.as_ref().and_then(|t| t.parse().ok());
            let end = end.filter(|end| *end > start).unwrap_or(start);
            let today = start < self.end && (end > self.start || start >= self.start);
            if !today {
                return None;
            }
            (start, end, false)
        };
        let hour = |at: Timestamp| self.zone.to_datetime(at).strftime("%H:%M").to_string();
        let people = event.attendees.iter().filter(|g| !g.me && !g.resource);
        Some(Placed {
            event: AgendaEvent {
                title: plain(&event.summary),
                place: plain(&event.location),
                calendar: calendar.to_owned(),
                all_day,
                from: (!all_day && start >= self.start).then(|| hour(start)),
                to: (!all_day && end <= self.end).then(|| hour(end)),
                start_ms: start.as_millisecond(),
                end_ms: end.as_millisecond(),
                guests: u32::try_from(people.count()).unwrap_or(u32::MAX),
                declined: event
                    .attendees
                    .iter()
                    .any(|g| g.me && g.response_status == "declined"),
            },
            uid: event.uid,
        })
    }

    /// Ordenada: primero los de todo el día y luego por hora. La misma cita en dos calendarios de
    /// la persona sale una vez, la del que va delante.
    pub(super) fn agenda(&self, placed: Vec<Placed>, unread: u32) -> GoogleAgenda {
        let mut seen = std::collections::HashSet::new();
        let mut events: Vec<_> = placed
            .into_iter()
            .filter(|p| {
                p.uid.is_empty() || seen.insert((p.uid.clone(), p.event.start_ms, p.event.end_ms))
            })
            .map(|p| p.event)
            .collect();
        events.sort_by_key(|e| (!e.all_day, e.start_ms, e.end_ms));
        let truncated = events.len() > MAX_EVENTS;
        events.truncate(MAX_EVENTS);
        GoogleAgenda {
            day: self.date.to_string(),
            events,
            truncated,
            unread,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn event(start: &str, end: &str) -> Event {
        let when = |at: &str| {
            let (date, date_time) = if at.contains('T') {
                (None, Some(at.to_owned()))
            } else {
                (Some(at.to_owned()), None)
            };
            When { date, date_time }
        };
        Event {
            uid: "u".into(),
            summary: "Cita".into(),
            start: when(start),
            end: when(end),
            ..Event::default()
        }
    }

    fn day(now: &str, zone: &str) -> Day {
        Day::of(now.parse().unwrap(), &TimeZone::get(zone).unwrap()).unwrap()
    }

    fn seen(day: &Day, start: &str, end: &str) -> Option<(Option<String>, Option<String>)> {
        day.event(event(start, end), "Personal")
            .map(|p| (p.event.from, p.event.to))
    }

    fn hours(from: Option<&str>, to: Option<&str>) -> Option<(Option<String>, Option<String>)> {
        Some((from.map(Into::into), to.map(Into::into)))
    }

    #[test]
    fn events_fall_on_the_day_of_this_computer() {
        let madrid = day("2026-12-22T23:30:00Z", "Europe/Madrid");
        assert_eq!(
            madrid.date.to_string(),
            "2026-12-23",
            "ya es mañana en Madrid"
        );
        // Otra zona se enseña a la hora de aquí.
        assert_eq!(
            seen(
                &madrid,
                "2026-12-23T09:00:00-05:00",
                "2026-12-23T10:30:00-05:00"
            ),
            hours(Some("15:00"), Some("16:30"))
        );
        // Cruza medianoche: de ayer a hoy, de hoy a mañana, y de ayer a mañana.
        let (before, today, after) = (
            "2026-12-22T23:00:00+01:00",
            "2026-12-23T01:00:00+01:00",
            "2026-12-24T02:00:00+01:00",
        );
        assert_eq!(seen(&madrid, before, today), hours(None, Some("01:00")));
        assert_eq!(seen(&madrid, today, after), hours(Some("01:00"), None));
        assert_eq!(seen(&madrid, before, after), hours(None, None));
        // El que acaba justo a medianoche no es del día siguiente, ni «sigue mañana».
        let (midnight, next) = ("2026-12-23T00:00:00+01:00", "2026-12-24T00:00:00+01:00");
        assert_eq!(seen(&madrid, before, midnight), None);
        assert_eq!(
            seen(&madrid, "2026-12-23T23:00:00+01:00", next),
            hours(Some("23:00"), Some("00:00"))
        );
        assert_eq!(seen(&madrid, next, "2026-12-24T01:00:00+01:00"), None);
        // Sin duración.
        assert_eq!(
            seen(&madrid, midnight, midnight),
            hours(Some("00:00"), Some("00:00"))
        );
    }

    #[test]
    fn whole_days_are_dates_without_zone() {
        for zone in ["Pacific/Kiritimati", "Europe/Madrid", "Pacific/Pago_Pago"] {
            let zone = TimeZone::get(zone).unwrap();
            let noon = zone
                .to_timestamp("2026-12-23T12:00".parse().unwrap())
                .unwrap();
            let day = Day::of(noon, &zone).unwrap();
            let is = |start: &str, end: &str| {
                day.event(event(start, end), "").is_some_and(|p| {
                    assert!(p.event.all_day && p.event.from.is_none() && p.event.to.is_none());
                    true
                })
            };
            assert!(is("2026-12-23", "2026-12-24"));
            assert!(is("2026-12-20", "2026-12-24"), "varios días");
            assert!(!is("2026-12-22", "2026-12-23"), "el último día no cuenta");
            assert!(!is("2026-12-24", "2026-12-25"));
            assert!(is("2026-12-23", "2026-12-23") && is("2026-12-23", "ayer"));
            assert!(!is("2026-12-22", "ayer"));
        }
    }

    #[test]
    fn days_with_a_clock_change_have_their_real_length() {
        // 25 horas en Madrid; la hora repetida también es de hoy.
        let autumn = day("2026-10-25T12:00:00Z", "Europe/Madrid");
        assert_eq!((autumn.end - autumn.start).as_secs(), 25 * 3600);
        assert_eq!(
            seen(&autumn, "2026-10-25T00:30:00Z", "2026-10-25T01:30:00Z"),
            hours(Some("02:30"), Some("02:30"))
        );
        // En Beirut el reloj salta de las 00:00 a la 01:00.
        let spring = day("2026-03-29T12:00:00Z", "Asia/Beirut");
        assert_eq!((spring.end - spring.start).as_secs(), 23 * 3600);
        assert_eq!(
            seen(&spring, "2026-03-28T22:00:00Z", "2026-03-28T23:00:00Z"),
            hours(Some("01:00"), Some("02:00"))
        );
    }

    #[test]
    fn cancelled_unreadable_and_working_places_are_left_out() {
        let day = day("2026-12-23T10:00:00Z", "Europe/Madrid");
        let good = event("2026-12-23T11:00:00Z", "2026-12-23T12:00:00Z");
        let with = |change: fn(&mut Event)| {
            let mut event = good.clone();
            change(&mut event);
            day.event(event, "").is_some()
        };
        assert!(with(|_| {}));
        assert!(!with(|e| e.status = "cancelled".into()));
        assert!(!with(|e| e.event_type = "workingLocation".into()));
        assert!(!with(|e| e.start = When::default()));
        assert!(!with(|e| e.start.date_time = Some("luego".into())));
    }

    #[test]
    fn foreign_text_is_one_short_line_and_people_are_only_counted() {
        let day = day("2026-12-23T10:00:00Z", "Europe/Madrid");
        let mut long = event("2026-12-23T11:00:00Z", "2026-12-23T12:00:00Z");
        long.summary = "Uno\n\tdos\u{0} ".to_owned() + &"x".repeat(500);
        long.location = " \n ".into();
        let guest = |me, resource, status: &str| Guest {
            me,
            resource,
            response_status: status.into(),
        };
        long.attendees = vec![
            guest(true, false, "declined"),
            guest(false, false, "accepted"),
            guest(false, true, "accepted"),
        ];
        let shown = day.event(long, "").unwrap().event;
        let title = shown.title.unwrap();
        assert!(title.starts_with("Uno dos xxx") && title.ends_with('…'));
        assert_eq!(title.chars().count(), MAX_TEXT + 1);
        assert_eq!((shown.place, shown.guests, shown.declined), (None, 1, true));
    }

    #[test]
    fn whole_days_go_first_and_the_same_event_in_two_calendars_once() {
        let day = day("2026-12-23T10:00:00Z", "Europe/Madrid");
        let place = |uid: &str, start: &str, end: &str, calendar: &str| {
            let mut event = event(start, end);
            event.uid = uid.into();
            day.event(event, calendar).unwrap()
        };
        let agenda = day.agenda(
            vec![
                place(
                    "b",
                    "2026-12-23T12:00:00Z",
                    "2026-12-23T13:00:00Z",
                    "Personal",
                ),
                place(
                    "a",
                    "2026-12-23T09:00:00Z",
                    "2026-12-23T10:00:00Z",
                    "Personal",
                ),
                place(
                    "b",
                    "2026-12-23T12:00:00Z",
                    "2026-12-23T13:00:00Z",
                    "Trabajo",
                ),
                // La misma serie, otra vez el mismo día.
                place(
                    "b",
                    "2026-12-23T15:00:00Z",
                    "2026-12-23T16:00:00Z",
                    "Personal",
                ),
                place("c", "2026-12-23", "2026-12-24", "Fiestas"),
            ],
            1,
        );
        let got: Vec<_> = agenda
            .events
            .iter()
            .map(|e| (e.calendar.as_str(), e.from.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("Fiestas", None),
                ("Personal", Some("10:00")),
                ("Personal", Some("13:00")),
                ("Personal", Some("16:00")),
            ]
        );
        assert_eq!((agenda.unread, agenda.truncated), (1, false));
        let many = (0..60)
            .map(|i| place(&i.to_string(), "2026-12-23", "2026-12-24", ""))
            .collect();
        let agenda = day.agenda(many, 0);
        assert_eq!((agenda.events.len(), agenda.truncated), (MAX_EVENTS, true));
    }

    const ZONES: [&str; 8] = [
        "Europe/Madrid",
        "America/New_York",
        "Asia/Kolkata",
        "Australia/Lord_Howe",
        "Asia/Beirut",
        "Pacific/Kiritimati",
        "Pacific/Pago_Pago",
        "America/Havana",
    ];

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2000))]

        /// Contra un modelo minuto a minuto: un evento es de hoy si algún minuto suyo lo es.
        #[test]
        fn a_timed_event_is_today_if_any_of_its_minutes_is(
            zone in 0..ZONES.len(),
            now in 1_767_225_600i64..1_830_297_600,
            shift in -3_000i64..3_000,
            minutes in 0i64..3_000,
            offset in -12i64..=14,
        ) {
            let zone = TimeZone::get(ZONES[zone]).unwrap();
            let now = Timestamp::from_second(now / 60 * 60).unwrap();
            let day = Day::of(now, &zone).unwrap();
            let at = |minute: i64| now + jiff::SignedDuration::from_mins(minute);
            let written = |t: Timestamp| {
                t.display_with_offset(jiff::tz::offset(offset as i8)).to_string()
            };
            let (start, end) = (at(shift), at(shift + minutes));
            let today = |t: Timestamp| zone.to_datetime(t).date() == zone.to_datetime(now).date();
            let expected = (0..minutes.max(1)).any(|m| today(at(shift + m)));
            let shown = day.event(event(&written(start), &written(end)), "");
            prop_assert_eq!(shown.is_some(), expected);
            if let Some(Placed { event, .. }) = shown {
                prop_assert_eq!(event.from.is_some(), today(start));
                let last = if minutes == 0 { end } else { at(shift + minutes - 1) };
                prop_assert_eq!(event.to.is_some(), today(last));
                // Y Google no lo deja fuera de lo que se le pide.
                let (from, to) = day.window();
                prop_assert!(start < to.parse().unwrap() && end >= from.parse().unwrap());
            }
        }

        #[test]
        fn a_whole_day_event_is_today_if_its_dates_say_so(
            zone in 0..ZONES.len(),
            now in 1_767_225_600i64..1_830_297_600,
            shift in -10i64..10,
            days in 1i64..10,
        ) {
            let zone = TimeZone::get(ZONES[zone]).unwrap();
            let day = Day::of(Timestamp::from_second(now).unwrap(), &zone).unwrap();
            let span = |n: i64| jiff::Span::new().days(n);
            let start = day.date + span(shift);
            let end = start + span(days);
            let shown = day.event(event(&start.to_string(), &end.to_string()), "");
            prop_assert_eq!(shown.is_some(), shift <= 0 && shift + days > 0);
            // En cualquier zona que tenga el calendario, cae en lo que se le pide a Google.
            for other in ZONES {
                let other = TimeZone::get(other).unwrap();
                let first = |d: Date| other.to_timestamp(d.at(0, 0, 0, 0)).unwrap();
                let (from, to) = day.window();
                if shown.is_some() {
                    prop_assert!(first(end) > from.parse().unwrap() && first(start) < to.parse().unwrap());
                }
            }
        }

        #[test]
        fn foreign_text_never_breaks_the_line_or_the_limit(text in "\\PC{0,300}|[\\x00-\\x1f a-z]{0,300}") {
            if let Some(shown) = plain(&text) {
                prop_assert!(!shown.chars().any(char::is_control));
                prop_assert!(shown.chars().count() <= MAX_TEXT + 1);
                prop_assert_eq!(shown.trim(), shown.as_str());
            }
        }
    }
}
