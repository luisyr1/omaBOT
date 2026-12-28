//! La vista solo puede leer el grafo elegido en el selector nativo.
use crate::folder::{Allowance, Dir, Skip};
use gtk::prelude::*;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use tauri::Manager;

fn selection_file(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_local_data_dir()
        .map(|dir| dir.join("logseq-root.json"))
        .map_err(|_| "No se pudo acceder a los ajustes de la app.".into())
}

#[derive(serde::Serialize, serde::Deserialize)]
struct Selection {
    path: PathBuf,
    device: u64,
    inode: u64,
}

fn open_profile(file: &Path) -> std::io::Result<std::fs::File> {
    let dir = file
        .parent()
        .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(dir)
}

fn anchored_file(dir: &std::fs::File, file: &Path) -> Result<PathBuf, String> {
    let name = file
        .file_name()
        .ok_or("No se pudo acceder a los ajustes de Logseq.")?;
    Ok(PathBuf::from(format!("/proc/self/fd/{}", dir.as_raw_fd())).join(name))
}

fn saved_root(file: &Path) -> Result<Option<Selection>, String> {
    let dir = match open_profile(file) {
        Ok(dir) => dir,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("No se pudo leer la carpeta guardada de Logseq.".into()),
    };
    let handle = match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(anchored_file(&dir, file)?)
    {
        Ok(handle) => handle,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("No se pudo leer la carpeta guardada de Logseq.".into()),
    };
    let metadata = handle
        .metadata()
        .map_err(|_| "No se pudo leer la carpeta guardada de Logseq.")?;
    if !metadata.is_file() || metadata.nlink() != 1 {
        return Err("No se pudo leer la carpeta guardada de Logseq.".into());
    }
    let mut bytes = Vec::new();
    handle
        .take(16_385)
        .read_to_end(&mut bytes)
        .map_err(|_| "No se pudo leer la carpeta guardada de Logseq.")?;
    if bytes.len() > 16_384 {
        return Err("No se pudo leer la carpeta guardada de Logseq.".into());
    }
    let selection: Selection = serde_json::from_slice(&bytes)
        .map_err(|_| "No se pudo leer la carpeta guardada de Logseq.".to_string())?;
    if !selection.path.is_absolute() {
        return Err("La carpeta guardada de Logseq no es válida.".into());
    }
    Ok(Some(selection))
}

fn save_root(file: &Path, selection: &Selection) -> Result<(), String> {
    let root = &selection.path;
    let dir = file
        .parent()
        .ok_or("No se pudo guardar la carpeta de Logseq.")?;
    let graph = root
        .canonicalize()
        .map_err(|_| "No se pudo leer la carpeta de Logseq.")?;
    let mut existing = dir;
    let mut missing = Vec::new();
    while !existing.exists() {
        missing.push(
            existing
                .file_name()
                .ok_or("No se pudo guardar la carpeta de Logseq.")?
                .to_owned(),
        );
        existing = existing
            .parent()
            .ok_or("No se pudo guardar la carpeta de Logseq.")?;
    }
    let mut target = existing
        .canonicalize()
        .map_err(|_| "No se pudo guardar la carpeta de Logseq.")?;
    for part in missing.iter().rev() {
        target.push(part);
    }
    if target.starts_with(&graph) {
        return Err("Elige un grafo que no contenga los ajustes de omaBOT.".into());
    }
    let handle = open_profile(file).map_err(|_| "No se pudo guardar la carpeta de Logseq.")?;
    let anchored = PathBuf::from(format!("/proc/self/fd/{}", handle.as_raw_fd()));
    let actual = anchored
        .canonicalize()
        .map_err(|_| "No se pudo guardar la carpeta de Logseq.")?;
    let inside_chosen_root = actual.ancestors().any(|ancestor| {
        std::fs::metadata(ancestor).is_ok_and(|metadata| {
            metadata.dev() == selection.device && metadata.ino() == selection.inode
        })
    });
    if actual.starts_with(&graph) || inside_chosen_root {
        return Err("Elige un grafo que no contenga los ajustes de omaBOT.".into());
    }
    let mut temporary = tempfile::NamedTempFile::new_in(&anchored)
        .map_err(|_| "No se pudo guardar la carpeta de Logseq.")?;
    serde_json::to_writer(&mut temporary, selection)
        .map_err(|_| "No se pudo guardar la carpeta de Logseq.")?;
    temporary
        .persist(anchored_file(&handle, file)?)
        .map_err(|_| "No se pudo guardar la carpeta de Logseq.")?;
    Ok(())
}

#[tauri::command]
pub(crate) async fn logseq_choose_folder(
    app: tauri::AppHandle,
) -> Result<Option<GraphTasks>, String> {
    let file = selection_file(&app)?;
    let (sender, receiver) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        glib::MainContext::default().spawn_local(async move {
            let dialog = gtk::FileChooserNative::new(
                Some("Elegir carpeta de Logseq"),
                None::<&gtk::Window>,
                gtk::FileChooserAction::SelectFolder,
                Some("Elegir"),
                Some("Cancelar"),
            );
            let response = dialog.run_future().await;
            let selected = if response == gtk::ResponseType::Accept {
                dialog.filename()
            } else {
                None
            };
            dialog.destroy();
            let _ = sender.send(selected);
        });
    })
    .map_err(|_| "No se pudo abrir el selector de carpeta.".to_string())?;
    let Some(root) = receiver
        .await
        .map_err(|_| "No se pudo abrir el selector de carpeta.")?
    else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || {
        let root = root
            .canonicalize()
            .map_err(|_| "No se pudo leer la carpeta de Logseq.")?;
        let graph = read_graph(&root, None)
            .map_err(|_| "No se pudo leer el grafo elegido. Comprueba pages y journals.")?;
        save_root(
            &file,
            &Selection {
                path: root,
                device: graph.identity.0,
                inode: graph.identity.1,
            },
        )?;
        Ok(Some(graph))
    })
    .await
    .map_err(|_| "No se pudo guardar la carpeta de Logseq.")?
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct Task {
    page: String,
    line: usize,
    marker: String,
    text: String,
    closed: Option<String>,
}

#[derive(Debug, serde::Serialize)]
pub(crate) struct GraphTasks {
    tasks: Vec<Task>,
    skipped: usize,
    /// Última nota diaria: delata una carpeta que ha dejado de sincronizarse.
    latest_journal: Option<String>,
    #[serde(skip)]
    identity: (u64, u64),
}

fn extract(
    page: &str,
    note: &str,
    tasks: &mut Vec<Task>,
    today: jiff::civil::Date,
) -> Result<(), Skip> {
    let mut fence = None;
    let lines: Vec<&str> = note.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        let block = line.trim_start().strip_prefix("- ");
        let content = block.unwrap_or(line).trim_start();
        if let Some(end) = fence {
            if content.starts_with(end) {
                fence = None;
            }
            continue;
        }
        fence = ["```", "~~~"].into_iter().find(|f| content.starts_with(f));
        if block.is_none() {
            continue;
        }
        let Some((marker, text)) = content.split_once(char::is_whitespace) else {
            continue;
        };
        if matches!(
            marker,
            "TODO" | "DOING" | "LATER" | "NOW" | "WAITING" | "DONE"
        ) && !text.trim().is_empty()
        {
            // Lo cerrado que la vista no va a enseñar no gasta cupo: sin fecha propia vale la de
            // la nota diaria y, si tampoco la hay, no se sabe si es de ayer o de hace años.
            let closed = if marker == "DONE" {
                let day = closed_date(&lines, index).or_else(|| {
                    let name = page.strip_prefix("journals/")?;
                    journal_day(name).map(|day| day.to_string())
                });
                match day {
                    Some(day) if recent_date(&day, today) => Some(day),
                    _ => continue,
                }
            } else {
                None
            };
            if tasks.len() >= 10_000 || text.len() > 8192 {
                return Err(Skip::TooBig);
            }
            tasks.push(Task {
                page: page.to_owned(),
                line: index + 1,
                marker: marker.to_owned(),
                text: text.trim().to_owned(),
                closed,
            });
        }
    }
    Ok(())
}

/// `2026_12_28.md`, el nombre habitual de las notas diarias.
fn journal_day(name: &str) -> Option<jiff::civil::Date> {
    let day = name.strip_suffix(".md")?;
    (day.len() == 10).then(|| day.replace('_', "-").parse().ok())?
}

fn recent_date(date: &str, today: jiff::civil::Date) -> bool {
    let Ok(date) = date.parse::<jiff::civil::Date>() else {
        return false;
    };
    let Ok(first) = today.checked_sub(jiff::SignedDuration::from_hours(29 * 24)) else {
        return true;
    };
    date >= first && date <= today
}

fn closed_date(lines: &[&str], index: usize) -> Option<String> {
    let line = lines[index];
    let indent = line.len() - line.trim_start().len();
    for next in &lines[index + 1..] {
        if next.trim().is_empty() {
            continue;
        }
        let next_indent = next.len() - next.trim_start().len();
        if next_indent <= indent
            || next.trim_start().starts_with("- ")
            || next.trim_start().starts_with("```")
            || next.trim_start().starts_with("~~~")
            || next_indent > indent + 2
        {
            break;
        }
        let Some(value) = next.trim_start().strip_prefix("CLOSED:") else {
            continue;
        };
        let value = value.trim().strip_prefix('[')?;
        if !value.contains(']') {
            return None;
        }
        let date = value.get(..10)?;
        if date.as_bytes().iter().enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                *b == b'-'
            } else {
                b.is_ascii_digit()
            }
        }) && value
            .as_bytes()
            .get(10)
            .is_some_and(|b| *b == b']' || b.is_ascii_whitespace())
        {
            return date
                .parse::<jiff::civil::Date>()
                .ok()
                .map(|_| date.to_string());
        }
        return None;
    }
    None
}

fn read_graph(path: &Path, expected: Option<(u64, u64)>) -> Result<GraphTasks, Skip> {
    let root = Dir::root(path, Allowance::new(Default::default(), 64 * 1024 * 1024))?;
    let identity = root.identity()?;
    if expected.is_some_and(|expected| expected != identity) {
        return Err(Skip::Odd);
    }
    let mut tasks = Vec::new();
    let mut found = false;
    let mut skipped = 0;
    let mut latest_journal = None;
    let today = jiff::ZonedDateTime::now().date();
    for name in ["journals", "pages"] {
        let dir = match root.dir(name) {
            Err(Skip::Missing) => continue,
            other => other?,
        };
        found = true;
        for entry in dir.entries() {
            if entry.is_dir
                || entry.is_link
                || entry.name.starts_with('.')
                || !entry.name.ends_with(".md")
            {
                continue;
            }
            if name == "journals" {
                latest_journal = journal_day(&entry.name)
                    .filter(|day| *day <= today)
                    .max(latest_journal);
            }
            let note = match dir.text(&entry.name, 1024 * 1024) {
                Ok(note) => note,
                Err(Skip::TooBig) => {
                    skipped += 1;
                    continue;
                }
                Err(error) => return Err(error),
            };
            let mut note_tasks = Vec::new();
            if extract(
                &format!("{name}/{}", entry.name),
                &note,
                &mut note_tasks,
                today,
            )
            .is_err()
                || tasks.len() + note_tasks.len() > 10_000
            {
                skipped += 1;
                continue;
            }
            tasks.extend(note_tasks);
        }
    }
    if !found {
        return Err(Skip::Missing);
    }
    if root.crowded() {
        return Err(Skip::TooBig);
    }
    Ok(GraphTasks {
        tasks,
        skipped,
        latest_journal: latest_journal.map(|day| day.to_string()),
        identity,
    })
}

#[tauri::command]
pub(crate) async fn logseq_tasks(app: tauri::AppHandle) -> Result<Option<GraphTasks>, String> {
    let file = selection_file(&app)?;
    tokio::task::spawn_blocking(move || {
        let Some(root) = saved_root(&file)? else {
            return Ok(None);
        };
        read_graph(&root.path, Some((root.device, root.inode)))
            .map(Some)
            .map_err(|error| match error {
                Skip::TooBig => "El grafo supera los límites de lectura de la bandeja.".into(),
                _ => "Revisa la carpeta de Logseq y los permisos de lectura de pages y journals."
                    .into(),
            })
    })
    .await
    .map_err(|_| "No se pudo consultar Logseq.".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn refresh_reads_only_open_blocks_and_never_follows_links() {
        let graph = tempfile::tempdir().unwrap();
        let root = graph.path();
        assert!(read_graph(root, None).is_err());
        let pages = root.join("pages");
        fs::create_dir(&pages).unwrap();
        let file = pages.join("nota.md");
        let body =
            "- DONE fin\n\t- NOW uno\n- TODO dos\n- ```\n- TODO ejemplo\n  ```\n- CANCELED fuera";
        fs::write(&file, body).unwrap();
        fs::write(pages.join(".oculta.md"), body).unwrap();
        std::os::unix::fs::symlink(&file, pages.join("otro.md")).unwrap();
        for _ in 0..2 {
            let tasks = read_graph(root, None).unwrap().tasks;
            assert_eq!(tasks.len(), 2);
            assert_eq!(tasks[0].line, 2);
            assert_eq!(tasks[1].text, "dos");
            assert_eq!(fs::read_to_string(&file).unwrap(), body);
        }
        fs::write(file, "- DONE fin").unwrap();
        assert!(read_graph(root, None).unwrap().tasks.is_empty());
    }

    #[test]
    fn latest_journal_ignores_future_and_unnamed_notes() {
        let graph = tempfile::tempdir().unwrap();
        let journals = graph.path().join("journals");
        fs::create_dir(&journals).unwrap();
        for name in [
            "2026_01_02.md",
            "2026_01_10.md",
            "9999_01_01.md",
            "ideas.md",
        ] {
            fs::write(journals.join(name), "- nota").unwrap();
        }
        let result = read_graph(graph.path(), None).unwrap();
        assert_eq!(result.latest_journal.as_deref(), Some("2026-01-10"));
    }

    #[test]
    fn oversized_note_does_not_hide_other_tasks() {
        let graph = tempfile::tempdir().unwrap();
        let pages = graph.path().join("pages");
        fs::create_dir(&pages).unwrap();
        fs::write(pages.join("grande.md"), "x".repeat(1024 * 1024 + 1)).unwrap();
        fs::write(
            pages.join("larga.md"),
            format!("- TODO {}", "x".repeat(8193)),
        )
        .unwrap();
        fs::write(pages.join("normal.md"), "- TODO visible").unwrap();
        let result = read_graph(graph.path(), None).unwrap();
        assert_eq!(result.skipped, 2);
        assert_eq!(result.tasks.len(), 1);
        assert_eq!(result.tasks[0].text, "visible");
    }

    #[test]
    fn closed_dates_belong_only_to_their_own_block() {
        let note = "- DONE primero\n  CLOSED: [2026-12-28 Mon 10:00]\n- DONE sin fecha\n- TODO otro\n  CLOSED: [2026-12-20 Sun]";
        let lines: Vec<&str> = note.lines().collect();
        assert_eq!(closed_date(&lines, 0).as_deref(), Some("2026-12-28"));
        assert_eq!(closed_date(&lines, 2), None);
        let mut tasks = Vec::new();
        let today = jiff::civil::date(2026, 12, 28);
        extract("pages/nota.md", note, &mut tasks, today).unwrap();
        let found: Vec<_> = tasks
            .iter()
            .map(|t| (t.line, t.closed.as_deref()))
            .collect();
        assert_eq!(found, [(1, Some("2026-12-28")), (4, None)]);
    }

    #[test]
    fn undated_closures_use_the_journal_day_and_spend_no_allowance_when_hidden() {
        let today = jiff::civil::date(2026, 12, 28);
        let many = "- DONE vieja\n".repeat(10_001);
        let mut tasks = Vec::new();
        for page in ["journals/2020_01_01.md", "pages/archivo.md"] {
            extract(page, &many, &mut tasks, today).unwrap();
        }
        extract(
            "journals/2026_12_20.md",
            "- DONE reciente",
            &mut tasks,
            today,
        )
        .unwrap();
        extract("pages/actual.md", "- TODO visible", &mut tasks, today).unwrap();
        let found: Vec<_> = tasks
            .iter()
            .map(|t| (t.text.as_str(), t.closed.as_deref()))
            .collect();
        assert_eq!(found, [("reciente", Some("2026-12-20")), ("visible", None)]);
    }

    #[test]
    fn selection_is_remembered_outside_the_graph() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("settings").join("root.json");
        let graph = temp.path().join("graph");
        fs::create_dir(&graph).unwrap();
        assert!(saved_root(&file).unwrap().is_none());
        fs::create_dir(file.parent().unwrap()).unwrap();
        let metadata = fs::metadata(&graph).unwrap();
        let selection = Selection {
            path: graph.clone(),
            device: metadata.dev(),
            inode: metadata.ino(),
        };
        save_root(&file, &selection).unwrap();
        assert_eq!(saved_root(&file).unwrap().unwrap().path, graph.clone());
        assert_eq!(fs::read_dir(graph).unwrap().count(), 0);
    }

    #[test]
    fn refuses_to_save_preferences_inside_the_selected_graph() {
        let graph = tempfile::tempdir().unwrap();
        let settings = graph.path().join("settings").join("root.json");
        let metadata = fs::metadata(graph.path()).unwrap();
        let selection = Selection {
            path: graph.path().to_path_buf(),
            device: metadata.dev(),
            inode: metadata.ino(),
        };
        assert!(save_root(&settings, &selection).is_err());
        assert!(!settings.exists());
    }

    #[test]
    fn refuses_replaced_root() {
        let temp = tempfile::tempdir().unwrap();
        let original = temp.path().join("graph");
        let replacement = temp.path().join("other");
        fs::create_dir_all(original.join("pages")).unwrap();
        fs::create_dir_all(replacement.join("pages")).unwrap();
        let identity = read_graph(&original, None).unwrap().identity;
        fs::rename(&original, temp.path().join("old")).unwrap();
        std::os::unix::fs::symlink(&replacement, &original).unwrap();
        assert!(read_graph(&original, Some(identity)).is_err());
    }

    #[test]
    fn refuses_linked_profile_and_unsafe_selection_files() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let profile = temp.path().join("profile");
        let other = temp.path().join("other");
        fs::create_dir(&other).unwrap();
        let file = other.join("root.json");
        fs::write(&file, br#"{"path":"/graph","device":1,"inode":1}"#).unwrap();
        symlink(&other, &profile).unwrap();
        assert!(saved_root(&profile.join("root.json")).is_err());

        let hard_link = other.join("second-name");
        fs::hard_link(&file, &hard_link).unwrap();
        assert!(saved_root(&file).is_err());
        fs::remove_file(&hard_link).unwrap();
        fs::remove_file(&file).unwrap();
        symlink(&hard_link, &file).unwrap();
        assert!(saved_root(&file).is_err());
        fs::remove_file(&file).unwrap();
        fs::write(&file, vec![b'x'; 16_385]).unwrap();
        assert!(saved_root(&file).is_err());
        fs::remove_file(&file).unwrap();
        assert!(
            std::process::Command::new("mkfifo")
                .arg(&file)
                .status()
                .unwrap()
                .success()
        );
        assert!(saved_root(&file).is_err());
    }

    #[test]
    fn old_completed_tasks_do_not_use_the_open_task_allowance() {
        let today = jiff::civil::date(2026, 12, 28);
        let mut tasks = Vec::new();
        let note = "- DONE viejo\n  CLOSED: [2020-01-01 Wed]\n".repeat(10_001);
        extract("journals/viejo.md", &note, &mut tasks, today).unwrap();
        extract("pages/actual.md", "- TODO visible", &mut tasks, today).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].text, "visible");
        assert!(recent_date("2026-11-29", today));
        assert!(!recent_date("2026-11-28", today));
    }

    #[test]
    fn incomplete_dates_and_code_are_not_treated_as_closures() {
        for note in [
            "- DONE uno\n  CLOSED: [2020-01-01",
            "- DONE dos\n  ```\n  CLOSED: [2020-01-01 Wed]\n  ```",
            "- DONE tres\n    CLOSED: [2020-01-01 Wed]",
        ] {
            assert_eq!(
                closed_date(&note.lines().collect::<Vec<_>>(), 0),
                None,
                "{note}"
            );
        }
    }
}
