//! Attached images: small previews that open full size.

use std::path::Path;
use std::sync::Arc;

use base64::Engine as _;
use gpui_kit::component::WindowExt;
use gpui_kit::component::dialog::Dialog;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClickEvent, ElementId, Image, ImageFormat, ObjectFit, Pixels, SharedString, Size, Window, div,
    img, px,
};

use crate::theme::Palette;

/// Larger files are attached all the same, without a preview.
const LARGEST: u64 = 25 * 1024 * 1024;

/// An image sent with a message. The service sends its bytes as base64.
pub fn decoded(mime: &str, data: &str) -> Option<Arc<Image>> {
    let format = ImageFormat::from_mime_type(mime)?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok().filter(|bytes| !bytes.is_empty())?;
    Some(Arc::new(Image::from_bytes(format, bytes)))
}

pub fn is_picture(path: &Path) -> bool {
    format_of(path).is_some()
}

/// Reads an image file. Call it off the main thread.
pub fn read(path: &Path) -> Option<Arc<Image>> {
    let format = format_of(path)?;
    if std::fs::metadata(path).ok()?.len() > LARGEST {
        return None;
    }
    Some(Arc::new(Image::from_bytes(format, std::fs::read(path).ok()?)))
}

fn format_of(path: &Path) -> Option<ImageFormat> {
    Some(match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "gif" => ImageFormat::Gif,
        "webp" => ImageFormat::Webp,
        "bmp" => ImageFormat::Bmp,
        "svg" => ImageFormat::Svg,
        "tif" | "tiff" => ImageFormat::Tiff,
        "ico" => ImageFormat::Ico,
        _ => return None,
    })
}

/// A preview of a fixed size, so nothing moves when the image has loaded. A click shows all of it.
#[derive(IntoElement)]
pub struct Preview {
    id: ElementId,
    image: Arc<Image>,
    name: SharedString,
    size: Size<Pixels>,
}

impl Preview {
    pub fn new(id: impl Into<ElementId>, image: Arc<Image>, name: SharedString, size: Size<Pixels>) -> Self {
        Self { id: id.into(), image, name, size }
    }
}

impl RenderOnce for Preview {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let p = Palette::of(cx);
        hold(&self.image, window, cx);
        let (image, name) = (self.image.clone(), self.name.clone());
        div()
            .id(self.id)
            .flex_none()
            .w(self.size.width)
            .h(self.size.height)
            .overflow_hidden()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(p.line_strong)
            .bg(p.lifted)
            .cursor_pointer()
            .hover(|preview| preview.border_color(p.muted))
            .tab_index(0)
            .focus_visible(|preview| preview.border_color(p.muted))
            .role(gpui_kit::Role::Button)
            .aria_label(SharedString::from(format!("Open {}", self.name)))
            .on_click(move |_: &ClickEvent, window, cx| open(image.clone(), name.clone(), window, cx))
            .child(img(self.image).size_full().object_fit(ObjectFit::Cover).with_fallback(move || unreadable(p)))
    }
}

/// Frees the decoded pixels once nothing on screen shows the image. A screenshot takes tens of megabytes.
fn hold(image: &Arc<Image>, window: &mut Window, cx: &mut App) {
    let held = image.clone();
    window.use_keyed_state(("picture", image.id()), cx, move |_, cx| {
        held.claim_asset(cx);
        cx.on_release(move |_, cx| held.release_asset(cx)).detach();
    });
}

fn unreadable(p: Palette) -> AnyElement {
    div().p_1().text_xs().text_color(p.muted).child("No preview").into_any_element()
}

fn open(image: Arc<Image>, name: SharedString, window: &mut Window, cx: &mut App) {
    window.open_dialog(cx, move |dialog: Dialog, window, cx| {
        let p = Palette::of(cx);
        let size = window.viewport_size();
        let height = (size.height - px(140.)).max(px(160.));
        hold(&image, window, cx);
        dialog.title(name.clone()).w((size.width - px(64.)).min(px(1400.))).margin_top(px(24.)).child(
            div().h(height).child(
                img(image.clone()).size_full().object_fit(ObjectFit::ScaleDown).with_fallback(move || unreadable(p)),
            ),
        )
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_images_with_bytes_get_a_preview() {
        assert!(decoded("image/png", "iVBORw0KGgo=").is_some());
        assert!(decoded("image/png", "").is_none());
        assert!(decoded("image/png", "not base64!").is_none());
        assert!(decoded("text/plain", "aGk=").is_none());
    }

    #[test]
    fn image_files_are_known_by_their_ending() {
        assert!(is_picture(Path::new("D:/shots/Login Page.PNG")));
        assert!(!is_picture(Path::new("src/main.rs")));
        assert!(!is_picture(Path::new("png")));
    }
}
