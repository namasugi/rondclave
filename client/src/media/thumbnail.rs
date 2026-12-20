use js_sys::{Array, ArrayBuffer, Object, Promise, Uint8Array};
use wasm_bindgen::closure::Closure;
use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::{future_to_promise, JsFuture};
use web_sys::{Blob, CanvasRenderingContext2d, HtmlCanvasElement, HtmlImageElement, Url};

use super::{is_image_type, MAX_FILE_BYTES, MAX_THUMB_BYTES, STATE};

const MAX_DIM: u32 = 8192;
const MAX_PIXELS: u64 = 24_000_000;
const DECODE_TIMEOUT_MS: i32 = 10_000;
const THUMB_EDGES: [u32; 3] = [256, 176, 112];
const BASE64_TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Browsers sometimes decode a different format from the supplied MIME, or
/// accept truncated data. Don't attach a thumbnail to a download-only file.
pub(crate) fn candidate(mime: &str, bytes: &[u8], size: u64) -> bool {
    let start = if bytes.len() > 16 {
        &bytes[..16]
    } else {
        bytes
    };
    let end = if bytes.len() > 12 {
        &bytes[bytes.len() - 12..]
    } else {
        bytes
    };
    match mime {
        "image/png" => {
            start == b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR"
                && end == b"\x00\x00\x00\x00IEND\xaeB`\x82"
        }
        "image/jpeg" => start.starts_with(&[0xff, 0xd8]) && end.ends_with(&[0xff, 0xd9]),
        "image/webp" => {
            if bytes.len() < 12 || size < 8 {
                return false;
            }
            let chunk_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as u64;
            start.starts_with(b"RIFF") && &start[8..12] == b"WEBP" && chunk_size == size - 8
        }
        "image/gif" => {
            (start.starts_with(b"GIF87a") || start.starts_with(b"GIF89a")) && end.ends_with(b";")
        }
        _ => false,
    }
}

pub(crate) fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = if chunk.len() > 1 {
            chunk[1] as usize
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            chunk[2] as usize
        } else {
            0
        };
        out.push(BASE64_TABLE[b0 >> 2] as char);
        out.push(BASE64_TABLE[((b0 & 0x03) << 4) | (b1 >> 4)] as char);
        if chunk.len() > 1 {
            out.push(BASE64_TABLE[((b1 & 0x0f) << 2) | (b2 >> 6)] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(BASE64_TABLE[b2 & 0x3f] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Decode one source at a time: even four small files can be very large in
/// memory on a phone. A failed thumbnail must never block sending the file.
pub(crate) fn thumbnail(file: JsValue, bytes: JsValue) -> Promise {
    let prev = STATE.with(|state| state.borrow().thumbnail_queue.clone());
    let next = future_to_promise(async move {
        let _ = JsFuture::from(prev).await;
        let res = render_thumbnail(file, bytes).await;
        Ok(res.unwrap_or(JsValue::NULL))
    });
    let next_for_queue = next.clone();
    // Don't retain the last preview in the queue.
    let tail = future_to_promise(async move {
        let _ = JsFuture::from(next_for_queue).await;
        Ok(JsValue::UNDEFINED)
    });
    STATE.with(|state| {
        state.borrow_mut().thumbnail_queue = tail;
    });
    next
}

struct ThumbnailCleanup {
    image: HtmlImageElement,
    canvas: HtmlCanvasElement,
    url: String,
    timeout_id: Option<f64>,
}

impl Drop for ThumbnailCleanup {
    fn drop(&mut self) {
        if let Some(id) = self.timeout_id.take() {
            if let Some(win) = web_sys::window() {
                crate::dom::clear_timeout(&win, id);
            }
        }
        let _ = self.image.remove_attribute("src");
        self.canvas.set_width(0);
        self.canvas.set_height(0);
        let _ = Url::revoke_object_url(&self.url);
    }
}

async fn read_edges(blob: &Blob, source: JsValue) -> Option<Vec<u8>> {
    if !source.is_null() && !source.is_undefined() {
        if let Some(arr) = source.dyn_ref::<Uint8Array>() {
            return Some(arr.to_vec());
        }
        let ctor_val =
            js_sys::Reflect::get(&js_sys::global(), &JsValue::from_str("Uint8Array")).ok()?;
        let ctor = ctor_val.dyn_ref::<js_sys::Function>()?;
        if let Ok(arr) = js_sys::Reflect::construct(ctor, &Array::of1(&source)) {
            if let Some(bytes) = arr.dyn_ref::<Uint8Array>() {
                return Some(bytes.to_vec());
            }
        }
        return None;
    }
    let head = blob.slice_with_f64_and_f64(0.0, 16.0).ok()?;
    let tail = blob.slice_with_f64(-12.0).ok()?;
    let parts = Array::of2(&head, &tail);
    let combined = Blob::new_with_blob_sequence(&parts).ok()?;
    let buf_val = JsFuture::from(combined.array_buffer()).await.ok()?;
    let buf = buf_val.dyn_into::<ArrayBuffer>().ok()?;
    Some(Uint8Array::new(&buf).to_vec())
}

async fn canvas_to_blob(
    canvas: &HtmlCanvasElement,
    mime: &str,
    quality: Option<f64>,
) -> Option<Blob> {
    let mut resolve_opt = None;
    let promise = Promise::new(&mut |resolve, _reject| {
        resolve_opt = Some(resolve);
    });
    let resolve = resolve_opt?;
    let cb = Closure::once(move |blob: JsValue| {
        let _ = resolve.call1(&JsValue::UNDEFINED, &blob);
    });
    let started = match quality {
        Some(q) => canvas.to_blob_with_type_and_encoder_options(
            cb.as_ref().unchecked_ref(),
            mime,
            &JsValue::from_f64(q),
        ),
        None => canvas.to_blob_with_type(cb.as_ref().unchecked_ref(), mime),
    };
    if started.is_err() {
        return None;
    }
    let val = JsFuture::from(promise).await.ok()?;
    drop(cb);
    val.dyn_into::<Blob>().ok()
}

async fn render_thumbnail(file_val: JsValue, source: JsValue) -> Option<JsValue> {
    let blob = file_val.dyn_ref::<Blob>()?;
    let raw_type = blob.type_();
    let mime = if raw_type == "image/jpg" {
        "image/jpeg"
    } else {
        raw_type.as_str()
    };
    let size_f = blob.size();
    if !is_image_type(mime) || size_f == 0.0 || size_f > MAX_FILE_BYTES || !size_f.is_finite() {
        return None;
    }
    let size = size_f as u64;

    // Inspect only the signature and trailer before handing the File to the image decoder.
    let edges = read_edges(blob, source).await?;
    if !candidate(mime, &edges, size) {
        return None;
    }

    let doc = crate::dom::document();
    let win = web_sys::window()?;
    let image = HtmlImageElement::new().ok()?;
    let canvas = doc
        .create_element("canvas")
        .ok()?
        .dyn_into::<HtmlCanvasElement>()
        .ok()?;
    let url = Url::create_object_url_with_blob(blob).ok()?;
    let mut guard = ThumbnailCleanup {
        image: image.clone(),
        canvas: canvas.clone(),
        url: url.clone(),
        timeout_id: None,
    };

    image.set_src(&url);

    let mut reject_opt = None;
    let timeout_promise = Promise::new(&mut |_resolve, reject| {
        reject_opt = Some(reject);
    });
    let reject = reject_opt?;
    let timeout_cb = Closure::once(move || {
        let _ = reject.call1(&JsValue::UNDEFINED, &JsValue::from_str("timeout"));
    });
    let timeout_id =
        crate::dom::set_timeout(&win, timeout_cb.as_ref().unchecked_ref(), DECODE_TIMEOUT_MS)
            .ok()?;
    guard.timeout_id = Some(timeout_id);

    let decode_promise = image.decode();
    let candidates = Array::of2(&decode_promise, &timeout_promise);
    let race_result = JsFuture::from(Promise::race(&candidates)).await;

    if let Some(id) = guard.timeout_id.take() {
        crate::dom::clear_timeout(&win, id);
    }
    drop(timeout_cb);

    race_result.ok()?;

    let w = image.natural_width();
    let h = image.natural_height();
    if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM || (w as u64) * (h as u64) > MAX_PIXELS {
        return None;
    }

    let ctx = canvas
        .get_context("2d")
        .ok()??
        .dyn_into::<CanvasRenderingContext2d>()
        .ok()?;

    for edge in THUMB_EDGES {
        let k = 1.0_f64.min(edge as f64 / w.max(h) as f64);
        let cw = 1_u32.max((w as f64 * k).round() as u32);
        let ch = 1_u32.max((h as f64 * k).round() as u32);
        canvas.set_width(cw);
        canvas.set_height(ch);
        crate::dom::set(
            ctx.as_ref(),
            "imageSmoothingQuality",
            &JsValue::from_str("high"),
        );
        ctx.draw_image_with_html_image_element_and_dw_and_dh(
            &image, 0.0, 0.0, cw as f64, ch as f64,
        )
        .ok()?;

        // Keep fine illustrations and transparent backgrounds intact if possible.
        let mut encoded = canvas_to_blob(&canvas, "image/png", None).await;
        let need_jpeg = encoded
            .as_ref()
            .map(|b| b.size() > MAX_THUMB_BYTES as f64)
            .unwrap_or(true);
        if need_jpeg {
            let _ = ctx.set_global_composite_operation("destination-over");
            ctx.set_fill_style_str("#fff");
            ctx.fill_rect(0.0, 0.0, cw as f64, ch as f64);
            encoded = canvas_to_blob(&canvas, "image/jpeg", Some(0.8)).await;
        }
        let Some(blob) = encoded else {
            continue;
        };
        let bsize = blob.size();
        if bsize == 0.0 || bsize > MAX_THUMB_BYTES as f64 {
            continue;
        }
        let buf_val = JsFuture::from(blob.array_buffer()).await.ok()?;
        let buf = buf_val.dyn_into::<ArrayBuffer>().ok()?;
        let bytes = Uint8Array::new(&buf).to_vec();
        let obj = Object::new();
        crate::dom::set(&obj, "mime", &JsValue::from_str(&blob.type_()));
        crate::dom::set(
            &obj,
            "data_base64",
            &JsValue::from_str(&base64_encode(&bytes)),
        );
        return Some(obj.into());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_validates_png_jpeg_webp_gif() {
        let mut png = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR".to_vec();
        png.extend_from_slice(b"\x00\x00\x00\x00IEND\xaeB`\x82");
        assert!(candidate("image/png", &png, 100));
        let mut bad_png = png.clone();
        *bad_png.last_mut().unwrap() = 0;
        assert!(!candidate("image/png", &bad_png, 100));

        let mut jpg = vec![0xff, 0xd8, 0xff, 0xe0];
        jpg.extend_from_slice(&[0; 20]);
        jpg.extend_from_slice(&[0xff, 0xd9]);
        assert!(candidate("image/jpeg", &jpg, jpg.len() as u64));
        assert!(!candidate(
            "image/jpeg",
            &jpg[..jpg.len() - 1],
            jpg.len() as u64
        ));

        let mut webp = b"RIFF".to_vec();
        webp.extend_from_slice(&92u32.to_le_bytes());
        webp.extend_from_slice(b"WEBP");
        webp.extend_from_slice(&[0; 16]);
        assert!(candidate("image/webp", &webp, 100));
        assert!(!candidate("image/webp", &webp, 99));

        let mut gif89 = b"GIF89a".to_vec();
        gif89.extend_from_slice(&[0; 16]);
        gif89.push(b';');
        assert!(candidate("image/gif", &gif89, gif89.len() as u64));
        let mut gif87 = b"GIF87a".to_vec();
        gif87.extend_from_slice(&[0; 16]);
        gif87.push(b';');
        assert!(candidate("image/gif", &gif87, gif87.len() as u64));
        assert!(!candidate(
            "image/gif",
            &gif89[..gif89.len() - 1],
            gif89.len() as u64
        ));
        assert!(!candidate("image/svg+xml", &gif89, gif89.len() as u64));
    }

    #[test]
    fn base64_encode_matches_standard_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(&[0xff, 0xee, 0xdd]), "/+7d");
    }
}
