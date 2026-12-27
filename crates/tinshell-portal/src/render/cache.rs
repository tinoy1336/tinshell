use super::*;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TextWidthEntry {
    pub(crate) text: String,
    pub(crate) family: String,
    pub(crate) size_bits: u64,
    pub(crate) weight: u8,
    pub(crate) ellipsize: bool,
    pub(crate) wrap_bits: Option<u64>,
    pub(crate) letter_spacing_bits: u64,
    pub(crate) width: f64,
}

pub(crate) const TEXT_WIDTH_CACHE_CAP: usize = 2048;

#[derive(Default)]
pub(crate) struct TextWidthCache {
    pub(crate) buckets: HashMap<u64, Vec<TextWidthEntry>>,
    pub(crate) count: usize,
}

thread_local! {
    pub(crate) static TEXT_WIDTH_CACHE: RefCell<TextWidthCache> = RefCell::new(TextWidthCache::default());
}

#[cfg(test)]
pub(crate) fn text_width_cache_len() -> usize {
    TEXT_WIDTH_CACHE.with(|cache| cache.borrow().count)
}

pub(crate) fn text_width_hash(text: &str, style: &tinshell_draw::TextStyle, weight: u8) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for byte in bytes {
            hash = (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    feed(text.as_bytes());
    feed(&[0]);
    feed(style.family.as_bytes());
    feed(&style.size_px.to_bits().to_le_bytes());
    feed(&[weight, u8::from(style.ellipsize)]);
    feed(
        &style
            .wrap_width
            .map(f64::to_bits)
            .unwrap_or(0)
            .to_le_bytes(),
    );
    feed(&style.letter_spacing.to_bits().to_le_bytes());
    hash
}

pub(crate) fn measure_text_width(text: &str, style: &tinshell_draw::TextStyle) -> f64 {
    let weight = match style.weight {
        TextStyleWeight::Normal => 0,
        TextStyleWeight::SemiBold => 1,
        TextStyleWeight::Bold => 2,
    };
    let size_bits = style.size_px.to_bits();
    let wrap_bits = style.wrap_width.map(f64::to_bits);
    let letter_spacing_bits = style.letter_spacing.to_bits();
    let hash = text_width_hash(text, style, weight);
    TEXT_WIDTH_CACHE.with(|cache| {
        {
            let cache = cache.borrow();
            if let Some(bucket) = cache.buckets.get(&hash)
                && let Some(entry) = bucket.iter().find(|entry| {
                    entry.text == text
                        && entry.family == style.family
                        && entry.size_bits == size_bits
                        && entry.weight == weight
                        && entry.ellipsize == style.ellipsize
                        && entry.wrap_bits == wrap_bits
                        && entry.letter_spacing_bits == letter_spacing_bits
                })
            {
                return entry.width;
            }
        }
        let width = measure_canvas(|canvas| {
            let layout = canvas.pango_layout_logical(text, style);
            canvas.layout_metrics(&layout).logical_width.ceil()
        });
        let mut cache = cache.borrow_mut();
        if cache.count >= TEXT_WIDTH_CACHE_CAP {
            cache.buckets.clear();
            cache.count = 0;
        }
        cache.buckets.entry(hash).or_default().push(TextWidthEntry {
            text: text.to_string(),
            family: style.family.clone(),
            size_bits,
            weight,
            ellipsize: style.ellipsize,
            wrap_bits,
            letter_spacing_bits,
            width,
        });
        cache.count += 1;
        width
    })
}
