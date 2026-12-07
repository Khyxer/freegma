//! Decoded images for image paints, shared by every renderer (canvas
//! workers, export) and kept with a mip chain so zoomed-out images stay smooth.

use fg_model::ImageAsset;
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};
use vello_cpu::peniko::ImageAlphaType;
use vello_cpu::{PixelMetadata, Pixmap};

/// Decoded pixels kept in memory before the least recently used are dropped.
const CACHE_BYTES: usize = 768 << 20;

/// An image at full size (level 0) and successive halvings.
pub struct Decoded {
    pub levels: Vec<Arc<Pixmap>>,
}

impl Decoded {
    fn bytes(&self) -> usize {
        self.levels.iter().map(|l| l.width() as usize * l.height() as usize * 4).sum()
    }

    /// The smallest level that still has at least `pixels_per_texel` ≥ 1 detail,
    /// given how many device pixels one full-size image pixel covers. Returns
    /// the level and its scale relative to full size (1, 2, 4, …).
    pub fn level_for(&self, device_per_image_px: f64) -> (Arc<Pixmap>, f64) {
        let mut k = 0;
        let mut factor = 1.0;
        while k + 1 < self.levels.len() && device_per_image_px * factor * 2.0 <= 1.0 {
            k += 1;
            factor *= 2.0;
        }
        (self.levels[k].clone(), factor)
    }
}

type Slot = Arc<OnceLock<Option<Arc<Decoded>>>>;

#[derive(Default)]
struct Cache {
    slots: HashMap<String, Slot>,
    order: VecDeque<String>,
    bytes: usize,
}

fn cache() -> &'static Mutex<Cache> {
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Decoded pixels of an image, decoding it on first use. `None` if the bytes
/// can't be decoded.
pub fn decoded(hash: &str, asset: &ImageAsset) -> Option<Arc<Decoded>> {
    let slot = {
        let mut c = cache().lock().expect("image cache");
        if let Some(pos) = c.order.iter().position(|h| h == hash) {
            let h = c.order.remove(pos).expect("present");
            c.order.push_back(h);
        }
        c.slots.entry(hash.to_string()).or_default().clone()
    };
    // Decode outside the lock; other threads wanting the same image wait here.
    let mut fresh = false;
    let result = slot
        .get_or_init(|| {
            fresh = true;
            decode(asset).map(Arc::new)
        })
        .clone();
    if fresh && let Some(d) = &result {
        let mut c = cache().lock().expect("image cache");
        c.order.push_back(hash.to_string());
        c.bytes += d.bytes();
        while c.bytes > CACHE_BYTES && c.order.len() > 1 {
            let old = c.order.pop_front().expect("non-empty");
            if let Some(s) = c.slots.remove(&old)
                && let Some(Some(d)) = s.get()
            {
                c.bytes -= d.bytes();
            }
        }
    }
    result
}

fn decode(asset: &ImageAsset) -> Option<Decoded> {
    let img = image::load_from_memory(&asset.bytes).ok()?.into_rgba8();
    let (w, h) = (img.width() as u16, img.height() as u16);
    let base = Pixmap::from_parts(img.into_raw(), w, h, PixelMetadata::new(ImageAlphaType::Alpha, true));
    let mut levels = vec![Arc::new(base)];
    while let Some(last) = levels.last()
        && (last.width() > 1 || last.height() > 1)
        && levels.len() < 16
    {
        let next = halve(last);
        levels.push(Arc::new(next));
    }
    Some(Decoded { levels })
}

/// 2x2 box filter on premultiplied pixels.
fn halve(src: &Pixmap) -> Pixmap {
    let (sw, sh) = (src.width() as usize, src.height() as usize);
    let (dw, dh) = (sw.div_ceil(2).max(1), sh.div_ceil(2).max(1));
    let data = src.data_as_u8_slice();
    let mut out = vec![0u8; dw * dh * 4];
    for y in 0..dh {
        for x in 0..dw {
            let mut acc = [0u32; 4];
            let mut n = 0;
            for (sx, sy) in [(2 * x, 2 * y), (2 * x + 1, 2 * y), (2 * x, 2 * y + 1), (2 * x + 1, 2 * y + 1)] {
                if sx < sw && sy < sh {
                    let i = (sy * sw + sx) * 4;
                    for c in 0..4 {
                        acc[c] += data[i + c] as u32;
                    }
                    n += 1;
                }
            }
            let o = (y * dw + x) * 4;
            for c in 0..4 {
                out[o + c] = ((acc[c] + n / 2) / n) as u8;
            }
        }
    }
    Pixmap::from_parts(out, dw as u16, dh as u16, PixelMetadata::new(ImageAlphaType::AlphaPremultiplied, src.may_have_transparency()))
}
