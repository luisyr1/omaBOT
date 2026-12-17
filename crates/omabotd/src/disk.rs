//! Medidas de disco (#388): espacio libre con `df` y lo que ocupa cada cosa de omaBOT.
//!
//! El aviso, el umbral y «liberar espacio» están en `crate::hub::disk`.

use std::path::{Path, PathBuf};

use omabot_proto::{DiskItemKind, DiskUsageItem};

use crate::worktrees::dir_size;

/// Un sistema de archivos según `df`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Fs {
    pub mount: Option<String>,
    pub total: u64,
    pub free: u64,
}

/// Espacio del sistema de archivos de `path` (la ruta, o su primer antecesor que exista).
pub(crate) async fn probe(path: &Path) -> Result<Fs, String> {
    let mut path = std::path::absolute(path).map_err(|e| e.to_string())?;
    while !path.exists() {
        if !path.pop() {
            return Err("la ruta no existe".into());
        }
    }
    #[cfg(target_os = "linux")]
    let out = crate::doctor::run_command(
        Path::new("df"),
        &[
            "--output=size,avail,target".as_ref(),
            "-B1".as_ref(),
            "--".as_ref(),
            path.as_os_str(),
        ],
    )
    .await
    .map_err(|e| format!("df: {e}"))?;
    #[cfg(target_os = "linux")]
    let parsed = parse_df(&out);
    // El `df` de macOS no tiene `--output` ni `-B1`: formato POSIX en KiB.
    #[cfg(not(target_os = "linux"))]
    let out = crate::doctor::run_command(
        Path::new("df"),
        &[
            "-P".as_ref(),
            "-k".as_ref(),
            "--".as_ref(),
            path.as_os_str(),
        ],
    )
    .await
    .map_err(|e| format!("df: {e}"))?;
    #[cfg(not(target_os = "linux"))]
    let parsed = parse_df_posix(&out);
    parsed.ok_or_else(|| "df: salida inesperada".to_owned())
}

/// `df -P -k`: cabecera y una línea con dispositivo, bloques de 1 KiB, usados,
/// disponibles, capacidad (`NN%`) y punto de montaje. El dispositivo y el montaje
/// pueden llevar espacios (`map auto_home`): se cuenta desde la capacidad.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub(crate) fn parse_df_posix(output: &[u8]) -> Option<Fs> {
    let text = std::str::from_utf8(output).ok()?;
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    lines.next()?;
    let line = lines.next()?;
    if lines.next().is_some() {
        return None;
    }
    let parts: Vec<&str> = line.split_whitespace().collect();
    let capacity = parts.iter().enumerate().skip(4).find_map(|(i, p)| {
        let digits = p.strip_suffix('%')?;
        (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(i)
    })?;
    let kib = |s: &str| s.parse::<u64>().ok()?.checked_mul(1024);
    let total = kib(parts[capacity - 3])?;
    let free = kib(parts[capacity - 1])?;
    let mount = &parts[capacity + 1..];
    Some(Fs {
        mount: (!mount.is_empty()).then(|| mount.join(" ")),
        total,
        free,
    })
}

/// `df --output=size,avail,target -B1`: cabecera y una línea.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn parse_df(output: &[u8]) -> Option<Fs> {
    let text = std::str::from_utf8(output).ok()?;
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    lines.next()?;
    let line = lines.next()?;
    if lines.next().is_some() {
        return None;
    }
    let mut parts = line.split_whitespace();
    let total = parts.next()?.parse().ok()?;
    let free = parts.next()?.parse().ok()?;
    // El punto de montaje puede llevar espacios: el resto de la línea.
    let mount: Vec<&str> = parts.collect();
    Some(Fs {
        mount: (!mount.is_empty()).then(|| mount.join(" ")),
        total,
        free,
    })
}

/// Directorios `target/` de Cargo dentro de un worktree: los que llevan `CACHEDIR.TAG` (lo
/// escribe Cargo), hasta tres niveles por debajo y sin entrar en `.git` ni `node_modules`.
pub(crate) fn target_dirs(worktree: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![(worktree.to_path_buf(), 0u8)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in entries.flatten() {
            // Sin seguir enlaces simbólicos: `file_type` no los resuelve.
            if !e.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let name = e.file_name();
            let path = e.path();
            if name == "target" && path.join("CACHEDIR.TAG").is_file() {
                out.push(path);
            } else if depth < 3 && name != ".git" && name != "node_modules" {
                stack.push((path, depth + 1));
            }
        }
    }
    out.sort();
    out
}

/// Desglose de lo que ocupa omaBOT, de mayor a menor. Bloquea (recorre directorios).
pub(crate) fn breakdown(data_dir: &Path, log_dir: Option<&Path>) -> Vec<DiskUsageItem> {
    let worktrees = data_dir.join("worktrees");
    let archive = data_dir.join(crate::hub::WORKTREE_ARCHIVE_DIR);
    let item = |kind, path: &Path, size_bytes| DiskUsageItem {
        kind,
        path: path.to_string_lossy().into_owned(),
        size_bytes,
    };
    let mut out = Vec::new();
    let checkpoints = worktrees.join(crate::checkpoints::DIR);
    let checkpoint_size = dir_size(&checkpoints);
    if checkpoint_size > 0 {
        out.push(item(
            DiskItemKind::Checkpoints,
            &checkpoints,
            checkpoint_size,
        ));
    }
    let wt_size = dir_size(&worktrees).saturating_sub(checkpoint_size);
    out.push(item(DiskItemKind::Worktrees, &worktrees, wt_size));
    let targets: u64 = std::fs::read_dir(&worktrees)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            e.file_name() != crate::checkpoints::DIR && e.file_type().is_ok_and(|t| t.is_dir())
        })
        .flat_map(|e| target_dirs(&e.path()))
        .map(|t| dir_size(&t))
        .sum();
    if targets > 0 {
        out.push(item(DiskItemKind::Targets, &worktrees, targets));
    }
    let archive_size = dir_size(&archive);
    if archive_size > 0 {
        out.push(item(DiskItemKind::Archive, &archive, archive_size));
    }
    let rest: u64 = std::fs::read_dir(data_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path() != worktrees && e.path() != archive)
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => dir_size(&e.path()),
            _ => e.metadata().map(|m| m.len()).unwrap_or(0),
        })
        .sum();
    out.push(item(DiskItemKind::Data, data_dir, rest));
    if let Some(logs) = log_dir {
        // Si los logs están dentro del directorio de datos ya cuentan en «datos».
        if !logs.starts_with(data_dir) {
            out.push(item(DiskItemKind::Logs, logs, dir_size(logs)));
        }
    }
    out.sort_by_key(|i| std::cmp::Reverse(i.size_bytes));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_df_output() {
        let out = b"     1B-blocks         Avail Mounted on\n 1000000 250000 /datos/mi disco\n";
        assert_eq!(
            parse_df(out),
            Some(Fs {
                mount: Some("/datos/mi disco".into()),
                total: 1_000_000,
                free: 250_000,
            })
        );
        assert_eq!(parse_df(b"cabecera\n"), None);
        assert_eq!(parse_df(b"cabecera\n1 2 /\n3 4 /\n"), None);
    }

    #[test]
    fn parses_posix_df_output() {
        let out = b"Filesystem 1024-blocks Used Available Capacity Mounted on\n\
                    map auto_home 100 40 60 40% /System/Volumes/Data/home\n";
        assert_eq!(
            parse_df_posix(out),
            Some(Fs {
                mount: Some("/System/Volumes/Data/home".into()),
                total: 102_400,
                free: 61_440,
            })
        );
        let spaced = b"cabecera\n/dev/disk1 1000 1 999 1% /Volumes/Mi disco\n";
        assert_eq!(
            parse_df_posix(spaced).unwrap().mount.as_deref(),
            Some("/Volumes/Mi disco")
        );
        assert_eq!(parse_df_posix(b"cabecera\n"), None);
        assert_eq!(parse_df_posix(b"cabecera\n/dev/x 1 2 3 /\n"), None);
    }

    #[tokio::test]
    async fn probes_a_real_path() {
        let dir = tempfile::tempdir().unwrap();
        // Una ruta que aún no existe mide la de su antecesor.
        let fs = probe(&dir.path().join("aún/no")).await.unwrap();
        assert!(fs.total > 0 && fs.free <= fs.total);
    }

    #[test]
    fn finds_cargo_targets_and_breaks_down() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let wt = data.join("worktrees/tarea");
        std::fs::create_dir_all(wt.join("target/debug")).unwrap();
        std::fs::write(wt.join("target/CACHEDIR.TAG"), "Signature").unwrap();
        std::fs::write(wt.join("target/debug/bin"), vec![0u8; 4000]).unwrap();
        // Un `target` sin la marca de Cargo no es de Cargo: no se toca.
        std::fs::create_dir_all(wt.join("docs/target")).unwrap();
        std::fs::write(wt.join("docs/target/nota.md"), "x").unwrap();
        std::fs::create_dir_all(wt.join("apps/app/src-tauri/target")).unwrap();
        std::fs::write(wt.join("apps/app/src-tauri/target/CACHEDIR.TAG"), "S").unwrap();
        std::fs::write(data.join("omabot.db"), vec![0u8; 100]).unwrap();
        let found = target_dirs(&wt);
        assert_eq!(
            found,
            vec![wt.join("apps/app/src-tauri/target"), wt.join("target")]
        );
        let b = breakdown(data, None);
        assert_eq!(b[0].kind, DiskItemKind::Worktrees);
        let targets = b.iter().find(|i| i.kind == DiskItemKind::Targets).unwrap();
        assert_eq!(targets.size_bytes, 4000 + 9 + 1);
        let rest = b.iter().find(|i| i.kind == DiskItemKind::Data).unwrap();
        assert_eq!(rest.size_bytes, 100);
    }
}
