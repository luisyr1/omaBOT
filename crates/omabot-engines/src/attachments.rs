//! Adjuntos de un turno y cómo se cuentan al modelo.
//!
//! El daemon guarda cada adjunto en disco y pasa al motor su ruta absoluta. Cada motor
//! decide cómo usarlo:
//!
//! - las imágenes de formatos con visión ([`TurnAttachment::is_vision_image`]) van como
//!   contenido multimodal cuando el motor lo admite (Claude Code con `stream-json`, Codex con
//!   `--image`, Chat Completions con `image_url`);
//! - todos los adjuntos se listan con su ruta al final del prompt ([`prompt_with_attachments`]),
//!   para que el modelo los abra con sus herramientas;
//! - los de texto pequeños llegan ya leídos ([`TurnAttachment::text`]) y se incluyen en línea.

use std::path::{Path, PathBuf};

use base64::Engine as _;

/// Tamaño máximo de una imagen que se manda como contenido multimodal (el de la API de
/// Anthropic; las de OpenAI admiten más). Las mayores van solo por ruta.
pub const MAX_VISION_IMAGE_BYTES: u64 = 5 * 1024 * 1024;

/// Un adjunto del turno, ya guardado en disco.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TurnAttachment {
    /// Ruta absoluta del fichero.
    pub path: PathBuf,
    /// Nombre saneado.
    pub name: String,
    pub mime: String,
    pub size: u64,
    /// Es una imagen (lo decide el daemon por su tipo).
    pub image: bool,
    /// Contenido, si es texto y es pequeño: va en línea en el prompt.
    pub text: Option<String>,
}

impl TurnAttachment {
    /// Imagen que los modelos con visión aceptan tal cual (PNG, JPEG, GIF o WebP) y no
    /// demasiado grande.
    pub fn is_vision_image(&self) -> bool {
        self.image
            && matches!(
                self.mime.as_str(),
                "image/png" | "image/jpeg" | "image/gif" | "image/webp"
            )
            && self.size <= MAX_VISION_IMAGE_BYTES
    }

    /// Contenido en base64, si se puede leer y no ha crecido por encima del límite.
    pub fn read_base64(&self) -> Option<String> {
        let bytes = std::fs::read(&self.path)
            .inspect_err(|e| tracing::warn!(path = %self.path.display(), "adjunto ilegible: {e}"))
            .ok()?;
        (bytes.len() as u64 <= MAX_VISION_IMAGE_BYTES)
            .then(|| base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    /// Directorio que contiene el fichero (para darle permiso de lectura al motor).
    pub fn dir(&self) -> Option<&Path> {
        self.path.parent()
    }
}

/// Tamaño legible: `245 B`, `12,3 KB`, `4,1 MB`.
pub fn human_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    let s = if b < KB {
        return format!("{bytes} B");
    } else if b < KB * KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{:.1} MB", b / (KB * KB))
    };
    s.replace('.', ",")
}

/// El prompt con la lista de adjuntos al final: nombre, tipo, tamaño y ruta absoluta, más
/// el contenido de los de texto pequeños. `inline_images`: las imágenes con visión ya van en
/// el propio mensaje (se indica para que el modelo no las vuelva a abrir).
pub fn prompt_with_attachments(
    prompt: &str,
    attachments: &[TurnAttachment],
    inline_images: bool,
) -> String {
    if attachments.is_empty() {
        return prompt.to_owned();
    }
    let mut out = if prompt.trim().is_empty() {
        String::from("(Mensaje sin texto: solo adjuntos.)")
    } else {
        prompt.to_owned()
    };
    out.push_str(
        "\n\nAdjuntos (ficheros locales; ábrelos con tus herramientas si los necesitas):\n",
    );
    for a in attachments {
        out.push_str(&format!(
            "- {} ({}, {}): {}",
            a.name,
            a.mime,
            human_size(a.size),
            a.path.display()
        ));
        if inline_images && a.is_vision_image() {
            out.push_str(" [imagen incluida en este mensaje]");
        }
        out.push('\n');
    }
    for a in attachments {
        if let Some(text) = &a.text {
            out.push_str(&format!(
                "\n--- contenido de {} ---\n{}\n--- fin de {} ---\n",
                a.name,
                text.trim_end(),
                a.name
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn att(name: &str, mime: &str, size: u64, image: bool) -> TurnAttachment {
        TurnAttachment {
            path: PathBuf::from(format!("/datos/attachments/x/{name}")),
            name: name.into(),
            mime: mime.into(),
            size,
            image,
            text: None,
        }
    }

    #[test]
    fn sizes() {
        assert_eq!(human_size(245), "245 B");
        assert_eq!(human_size(12_595), "12,3 KB");
        assert_eq!(human_size(5 * 1024 * 1024), "5,0 MB");
    }

    #[test]
    fn prompt_lists_paths_and_inline_text() {
        assert_eq!(prompt_with_attachments("hola", &[], true), "hola");
        let mut notes = att("notas.md", "text/markdown", 10, false);
        notes.text = Some("# Hola\n".into());
        let atts = [att("captura.png", "image/png", 245, true), notes];
        let p = prompt_with_attachments("¿Qué ves?", &atts, true);
        assert!(p.starts_with("¿Qué ves?\n\nAdjuntos"));
        assert!(p.contains(
            "- captura.png (image/png, 245 B): /datos/attachments/x/captura.png [imagen incluida"
        ));
        assert!(p.contains("- notas.md (text/markdown, 10 B): /datos/attachments/x/notas.md\n"));
        assert!(p.contains("--- contenido de notas.md ---\n# Hola\n--- fin de notas.md ---"));
        let p = prompt_with_attachments("", &atts[..1], false);
        assert!(p.starts_with("(Mensaje sin texto"));
        assert!(!p.contains("[imagen incluida"));
    }

    #[test]
    fn vision_images() {
        assert!(att("a.png", "image/png", 10, true).is_vision_image());
        assert!(!att("a.svg", "image/svg+xml", 10, true).is_vision_image());
        assert!(!att("a.png", "image/png", MAX_VISION_IMAGE_BYTES + 1, true).is_vision_image());
        assert!(!att("a.png", "image/png", 10, false).is_vision_image());
    }
}
