//! Biblioteca local. Se resuelve y se lee en el daemon, no en la webview.

use std::collections::HashSet;
use std::fs::{File, Metadata};
use std::io::{Read, Seek, SeekFrom};
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use base64::Engine as _;
use omabot_proto::{
    Attachment, BotId, BotLibrary, ErrorCode, LibraryFile, LibraryFileRef, LibraryLink,
    MAX_DOWNLOAD_CHUNK, MessageId, Reply,
};
use rustix::fd::OwnedFd;
use rustix::fs::{CWD, Dir, FileType, Mode, OFlags, ResolveFlags, fstat, openat2};

use super::{Failure, Hub, bad, not_found};

const FILES_PER_ROOT: usize = 200;
const MAX_ENTRIES: usize = 8000;
const MAX_DEPTH: usize = 12;
const MAX_PATH: usize = 512;
const MAX_ATTACHMENTS: u32 = 160;
const MAX_MESSAGES: u32 = 150;
const MAX_LINKS: usize = 80;
const MAX_URL: usize = 512;

#[derive(Clone, Copy, PartialEq, Eq)]
enum RootKind {
    Workspace,
    Workdir,
    Attachments,
}

struct Root {
    path: PathBuf,
    kind: RootKind,
}

impl Root {
    fn open(&self) -> Result<OwnedFd, Failure> {
        open_root(&self.path)
    }

    fn check(&self, path: &str) -> Result<(), Failure> {
        if path.is_empty()
            || path.len() > MAX_PATH
            || path.contains('\\')
            || path.chars().any(char::is_control)
            || path.split('/').any(|p| p.is_empty() || p.starts_with('.'))
            || (self.kind == RootKind::Workspace
                && path.split('/').next().is_some_and(|p| {
                    omabot_proto::BOT_FILES.contains(&p) || p == omabot_proto::BOT_FILE_ROUND
                }))
        {
            return Err(bad("ruta no permitida en la biblioteca"));
        }
        Ok(())
    }

    fn files(&self) -> (Vec<LibraryFile>, bool) {
        let Ok(root) = self.open() else {
            return (Vec::new(), false);
        };
        let mut files = Vec::new();
        let mut directories = vec![String::new()];
        let mut scanned = 0;
        let mut limited = false;
        'scan: while let Some(dir) = directories.pop() {
            let at = if dir.is_empty() { "." } else { &dir };
            let Ok(entries) =
                below(&root, at, OFlags::RDONLY | OFlags::DIRECTORY).and_then(Dir::new)
            else {
                continue;
            };
            for entry in entries {
                scanned += 1;
                if scanned > MAX_ENTRIES || files.len() == FILES_PER_ROOT {
                    limited = true;
                    break 'scan;
                }
                let Ok(entry) = entry else { break };
                let Ok(name) = entry.file_name().to_str() else {
                    continue;
                };
                let path = if dir.is_empty() {
                    name.to_owned()
                } else {
                    format!("{dir}/{name}")
                };
                if self.check(&path).is_err() {
                    continue;
                }
                let Ok(fd) = below(&root, &path, OFlags::PATH) else {
                    continue;
                };
                let Ok(stat) = fstat(&fd) else { continue };
                match FileType::from_raw_mode(stat.st_mode) {
                    FileType::Directory if path.split('/').count() < MAX_DEPTH => {
                        directories.push(path)
                    }
                    FileType::Directory => limited = true,
                    FileType::RegularFile if stat.st_nlink == 1 => {
                        let file = match self.kind {
                            RootKind::Workspace => LibraryFileRef::Workspace { path },
                            RootKind::Workdir => LibraryFileRef::Workdir { path },
                            RootKind::Attachments => continue,
                        };
                        files.push(LibraryFile {
                            file,
                            name: name.into(),
                            size: stat.st_size.max(0) as u64,
                            message_id: None,
                        });
                    }
                    _ => {}
                }
            }
        }
        files.sort_by(|a, b| relative_path(&a.file).cmp(relative_path(&b.file)));
        (files, limited)
    }

    fn read(&self, path: &str, offset: u64) -> Result<Reply, Failure> {
        self.check(path)?;
        let root = self.open()?;
        let mut file = open_regular_below(&root, Path::new(path))?;
        let metadata = file.metadata().map_err(|_| forbidden_path())?;
        let version = revision(&metadata);
        let size = metadata.len();
        if metadata.nlink() != 1 || offset > size {
            return Err(bad("el fichero de la biblioteca ha cambiado"));
        }
        file.seek(SeekFrom::Start(offset))
            .map_err(|_| forbidden_path())?;
        let mut bytes = Vec::new();
        (&mut file)
            .take((MAX_DOWNLOAD_CHUNK as u64).min(size - offset))
            .read_to_end(&mut bytes)
            .map_err(|_| forbidden_path())?;
        if file.metadata().map(|m| revision(&m)).ok().as_deref() != Some(&version) {
            return Err(bad("el fichero de la biblioteca ha cambiado"));
        }
        Ok(Reply::BotLibraryFileData {
            name: path.rsplit('/').next().unwrap_or_default().into(),
            size,
            revision: version,
            eof: offset + bytes.len() as u64 == size,
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
        })
    }

    fn message_relative<'a>(&self, raw: &'a str) -> Option<&'a str> {
        if !raw.starts_with('/') {
            return Some(raw.strip_prefix("./").unwrap_or(raw));
        }
        // No normalizar el texto antes de comprobar los componentes (incluidos los '..').
        if raw
            .split('/')
            .skip(1)
            .any(|p| p.is_empty() || matches!(p, "." | ".."))
        {
            return None;
        }
        Path::new(raw).strip_prefix(&self.path).ok()?.to_str()
    }
}

fn relative_path(file: &LibraryFileRef) -> &str {
    match file {
        LibraryFileRef::Workspace { path } | LibraryFileRef::Workdir { path } => path,
        _ => "",
    }
}

fn below(root: &OwnedFd, path: &str, flags: OFlags) -> rustix::io::Result<OwnedFd> {
    resolve_below(root, Path::new(path), flags)
}

pub(crate) fn open_root(path: &Path) -> Result<OwnedFd, Failure> {
    openat2(
        CWD,
        path,
        OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::NO_SYMLINKS,
    )
    .map_err(path_error)
}

pub(crate) fn resolve_below(
    root: &OwnedFd,
    path: &Path,
    flags: OFlags,
) -> rustix::io::Result<OwnedFd> {
    openat2(
        root,
        path,
        flags | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS | ResolveFlags::NO_XDEV,
    )
}

pub(crate) fn open_regular_below(root: &OwnedFd, path: &Path) -> Result<File, Failure> {
    let fd = resolve_below(root, path, OFlags::PATH).map_err(path_error)?;
    let stat = fstat(&fd).map_err(path_error)?;
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile || stat.st_nlink != 1 {
        return Err(forbidden_path());
    }
    // O_PATH no activa dispositivos ni bloquea en tuberías. Se lee el mismo
    // inodo que se comprobó, aunque el nombre se sustituya después.
    File::open(format!("/proc/self/fd/{}", fd.as_raw_fd())).map_err(|_| forbidden_path())
}

fn revision(meta: &Metadata) -> String {
    format!(
        "{}:{}:{}:{}:{}:{}:{}",
        meta.dev(),
        meta.ino(),
        meta.len(),
        meta.mtime(),
        meta.mtime_nsec(),
        meta.ctime(),
        meta.ctime_nsec(),
    )
}

fn forbidden_path() -> Failure {
    (
        ErrorCode::Forbidden,
        "ruta no permitida en la biblioteca".into(),
    )
}

fn path_error(err: rustix::io::Errno) -> Failure {
    if err == rustix::io::Errno::NOENT {
        not_found("no se encuentra el fichero de la biblioteca")
    } else {
        forbidden_path()
    }
}

fn output_path(attachment: &Attachment) -> String {
    format!("{}/{}", attachment.id, attachment.name)
}

fn links(messages: Vec<(MessageId, String)>) -> Vec<LibraryLink> {
    static URL: LazyLock<Option<regex::Regex>> =
        LazyLock::new(|| regex::Regex::new(r#"https?://[^\s<>"`\[\]()]+"#).ok());
    let Some(regex) = URL.as_ref() else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    messages
        .into_iter()
        .flat_map(|(message_id, text)| {
            regex
                .find_iter(&text)
                .filter_map(|m| {
                    let raw = m
                        .as_str()
                        .trim_end_matches(['.', ',', ';', '!', '?', '»', '”']);
                    if raw.len() > MAX_URL {
                        return None;
                    }
                    let url = reqwest::Url::parse(raw).ok()?;
                    if !url.username().is_empty()
                        || url.password().is_some()
                        || url.host_str().is_none()
                    {
                        return None;
                    }
                    Some(LibraryLink {
                        url: url.into(),
                        message_id,
                    })
                })
                .collect::<Vec<_>>()
        })
        .filter(|link| seen.insert(link.url.clone()))
        .take(MAX_LINKS + 1)
        .collect()
}

impl Hub {
    fn library_roots(&self, bot_id: BotId) -> Result<Vec<Root>, Failure> {
        let bot = self.active_bot(bot_id)?;
        let workspace =
            std::path::absolute(self.identity.bot_dir(bot_id)).map_err(|_| forbidden_path())?;
        let mut roots = vec![Root {
            path: workspace,
            kind: RootKind::Workspace,
        }];
        let data = std::path::absolute(&self.config.data_dir).map_err(|_| forbidden_path())?;
        if let Some(dir) = bot.workdir
            && let Ok(path) = std::path::absolute(dir)
            && !path
                .components()
                .any(|c| c == std::path::Component::ParentDir)
            && !path.starts_with(&data)
            && !data.starts_with(&path)
        {
            roots.push(Root {
                path,
                kind: RootKind::Workdir,
            });
        }
        Ok(roots)
    }

    fn attachment_root(&self) -> Root {
        Root {
            path: self.config.data_dir.join("attachments"),
            kind: RootKind::Attachments,
        }
    }

    pub(super) async fn list_bot_library(&self, bot: BotId) -> Result<Reply, Failure> {
        let roots = self.library_roots(bot)?;
        let (attachments, messages) = self.dbx(|s| {
            Ok((
                s.library_attachments(bot, MAX_ATTACHMENTS + 1)?,
                s.library_messages(bot, MAX_MESSAGES + 1)?,
            ))
        })?;
        tokio::task::spawn_blocking(move || {
            let mut limited = attachments.len() > MAX_ATTACHMENTS as usize
                || messages.len() > MAX_MESSAGES as usize;
            let mut files: Vec<_> = attachments
                .into_iter()
                .take(MAX_ATTACHMENTS as usize)
                .map(|(a, message)| LibraryFile {
                    file: LibraryFileRef::Attachment { id: a.id },
                    name: a.name,
                    size: a.size,
                    message_id: Some(message),
                })
                .collect();
            for root in roots {
                let (entries, cut) = root.files();
                limited |= cut;
                files.extend(entries);
            }
            let mut links = links(messages.into_iter().take(MAX_MESSAGES as usize).collect());
            limited |= links.len() > MAX_LINKS;
            links.truncate(MAX_LINKS);
            Reply::BotLibrary {
                library: BotLibrary {
                    files,
                    links,
                    limited,
                },
            }
        })
        .await
        .map_err(|_| (ErrorCode::Internal, "no se pudo leer la biblioteca".into()))
    }

    pub(super) async fn read_bot_library_file(
        &self,
        bot: BotId,
        file: LibraryFileRef,
        offset: u64,
    ) -> Result<Reply, Failure> {
        let roots = self.library_roots(bot)?;
        let attachments = self.attachment_root();
        let attached = match &file {
            LibraryFileRef::Attachment { id } => {
                let (a, message) = self
                    .dbx(|s| s.get_attachment(*id))?
                    .ok_or_else(forbidden_path)?;
                let message = message.ok_or_else(forbidden_path)?;
                if !self.dbx(|s| s.is_bot_message(bot, message))? {
                    return Err(forbidden_path());
                }
                Some(output_path(&a))
            }
            LibraryFileRef::MessagePath { message_id, path } => {
                if !self.dbx(|s| s.is_bot_message(bot, *message_id))? {
                    return Err(forbidden_path());
                }
                // Una referencia solo por nombre puede corresponder a la copia del chat.
                let name = path.strip_prefix("./").unwrap_or(path);
                if name.contains('/') {
                    None
                } else {
                    self.dbx(|s| s.message_attachments(*message_id))?
                        .iter()
                        .find(|a| a.name == name)
                        .map(output_path)
                }
            }
            _ => None,
        };
        tokio::task::spawn_blocking(move || {
            if let Some(path) = attached {
                return attachments.read(&path, offset);
            }
            match file {
                LibraryFileRef::Workspace { path } => roots[0].read(&path, offset),
                LibraryFileRef::Workdir { path } => roots
                    .iter()
                    .find(|r| r.kind == RootKind::Workdir)
                    .ok_or_else(forbidden_path)?
                    .read(&path, offset),
                LibraryFileRef::MessagePath { path, .. } => {
                    let mut failure = forbidden_path();
                    // Una ruta relativa se refiere primero al directorio configurado del bot.
                    for root in roots.iter().rev() {
                        if let Some(relative) = root.message_relative(&path) {
                            match root.read(relative, offset) {
                                Ok(reply) => return Ok(reply),
                                Err(err) if err.0 == ErrorCode::NotFound => failure = err,
                                Err(err) => return Err(err),
                            }
                        }
                    }
                    Err(failure)
                }
                LibraryFileRef::Attachment { .. } => Err(forbidden_path()),
            }
        })
        .await
        .map_err(|_| {
            (
                ErrorCode::Internal,
                "no se pudo leer el fichero de la biblioteca".into(),
            )
        })?
    }
}
