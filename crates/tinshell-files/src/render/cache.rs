use super::*;

pub(crate) const TEXT_LAYOUT_CACHE_CAP: usize = 4096;
pub(crate) const ROW_TEXT_CACHE_CAP: usize = 512;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct TextLayoutKey {
    pub(crate) text: String,
    pub(crate) family: String,
    pub(crate) size_bits: u64,
    pub(crate) weight: u8,
    pub(crate) colour: [u64; 4],
    pub(crate) wrap_bits: Option<u64>,
    pub(crate) ellipsize: bool,
}

impl TextLayoutKey {
    pub(super) fn hash_value(&self) -> u64 {
        text_layout_hash(
            &self.family,
            &self.text,
            self.size_bits,
            self.weight,
            self.colour,
            self.wrap_bits,
            self.ellipsize,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn matches(
        &self,
        family: &str,
        text: &str,
        size_bits: u64,
        weight: u8,
        colour: [u64; 4],
        wrap_bits: Option<u64>,
        ellipsize: bool,
    ) -> bool {
        self.family == family
            && self.text == text
            && self.size_bits == size_bits
            && self.weight == weight
            && self.colour == colour
            && self.wrap_bits == wrap_bits
            && self.ellipsize == ellipsize
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn text_layout_hash(
    family: &str,
    text: &str,
    size_bits: u64,
    weight: u8,
    colour: [u64; 4],
    wrap_bits: Option<u64>,
    ellipsize: bool,
) -> u64 {
    let mut hasher = DefaultHasher::new();
    family.hash(&mut hasher);
    text.hash(&mut hasher);
    size_bits.hash(&mut hasher);
    weight.hash(&mut hasher);
    colour.hash(&mut hasher);
    wrap_bits.hash(&mut hasher);
    ellipsize.hash(&mut hasher);
    hasher.finish()
}

pub(crate) struct CachedTextLayout {
    pub(crate) layout: Layout,
    pub(crate) metrics: LayoutMetrics,
}

pub(crate) struct TextLayoutCache {
    pub(crate) entries: HashMap<u64, Vec<(TextLayoutKey, Rc<CachedTextLayout>)>>,
    pub(crate) order: VecDeque<TextLayoutKey>,
    pub(crate) len: usize,
}

impl TextLayoutCache {
    pub(super) fn new() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            len: 0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn get(
        &self,
        family: &str,
        text: &str,
        size_bits: u64,
        weight: u8,
        colour: [u64; 4],
        wrap_bits: Option<u64>,
        ellipsize: bool,
    ) -> Option<Rc<CachedTextLayout>> {
        let hash = text_layout_hash(
            family, text, size_bits, weight, colour, wrap_bits, ellipsize,
        );
        self.entries.get(&hash).and_then(|bucket| {
            bucket
                .iter()
                .find(|(key, _)| {
                    key.matches(
                        family, text, size_bits, weight, colour, wrap_bits, ellipsize,
                    )
                })
                .map(|(_, value)| Rc::clone(value))
        })
    }

    pub(super) fn insert(&mut self, key: TextLayoutKey, value: Rc<CachedTextLayout>) {
        if self.len >= TEXT_LAYOUT_CACHE_CAP
            && let Some(oldest) = self.order.pop_front()
        {
            let hash = oldest.hash_value();
            if let Some(bucket) = self.entries.get_mut(&hash) {
                if let Some(position) = bucket.iter().position(|(stored, _)| *stored == oldest) {
                    bucket.remove(position);
                }
                if bucket.is_empty() {
                    self.entries.remove(&hash);
                }
            }
            self.len = self.len.saturating_sub(1);
        }
        let hash = key.hash_value();
        self.order.push_back(key.clone());
        self.entries.entry(hash).or_default().push((key, value));
        self.len += 1;
    }
}

thread_local! {
    static TEXT_LAYOUT_CACHE: RefCell<TextLayoutCache> =
        RefCell::new(TextLayoutCache::new());
    static TEXT_LAYOUT_STATS: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}

pub(crate) fn weight_bits(weight: TextStyleWeight) -> u8 {
    match weight {
        TextStyleWeight::Normal => 0,
        TextStyleWeight::SemiBold => 1,
        TextStyleWeight::Bold => 2,
    }
}

pub(crate) fn paint_bits(paint: Paint) -> [u64; 4] {
    [
        paint.r.to_bits(),
        paint.g.to_bits(),
        paint.b.to_bits(),
        paint.a.to_bits(),
    ]
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn cached_text_layout(
    family: &str,
    text: &str,
    size: f64,
    colour: Paint,
    weight: TextStyleWeight,
    wrap_width: Option<f64>,
    ellipsize: bool,
    build: impl FnOnce() -> (Layout, LayoutMetrics),
) -> Rc<CachedTextLayout> {
    let size_bits = size.to_bits();
    let weight = weight_bits(weight);
    let colour = paint_bits(colour);
    let wrap_bits = wrap_width.map(f64::to_bits);
    if let Some(hit) = TEXT_LAYOUT_CACHE.with(|cache| {
        cache.borrow().get(
            family, text, size_bits, weight, colour, wrap_bits, ellipsize,
        )
    }) {
        TEXT_LAYOUT_STATS.with(|stats| {
            let (hits, misses) = stats.get();
            stats.set((hits + 1, misses));
        });
        return hit;
    }
    let (layout, metrics) = build();
    let cached = Rc::new(CachedTextLayout { layout, metrics });
    let key = TextLayoutKey {
        text: text.to_string(),
        family: family.to_string(),
        size_bits,
        weight,
        colour,
        wrap_bits,
        ellipsize,
    };
    TEXT_LAYOUT_CACHE.with(|cache| cache.borrow_mut().insert(key, Rc::clone(&cached)));
    TEXT_LAYOUT_STATS.with(|stats| {
        let (hits, misses) = stats.get();
        stats.set((hits, misses + 1));
    });
    cached
}

#[cfg(test)]
pub(crate) fn reset_text_layout_cache_stats() {
    TEXT_LAYOUT_STATS.with(|stats| stats.set((0, 0)));
}

#[cfg(test)]
pub(crate) fn text_layout_cache_stats() -> (u64, u64) {
    TEXT_LAYOUT_STATS.with(|stats| stats.get())
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct RowTextIdentity {
    pub(crate) display_name: String,
    pub(crate) kind: u8,
    pub(crate) is_dir: bool,
    pub(crate) is_symlink: bool,
    pub(crate) is_executable: bool,
    pub(crate) hidden: bool,
    pub(crate) size: u64,
    pub(crate) modified_ms: u64,
}

impl RowTextIdentity {
    pub(super) fn matches(&self, entry: &DirEntry, kind: u8) -> bool {
        self.display_name == entry.display_name
            && self.kind == kind
            && self.is_dir == entry.is_dir
            && self.is_symlink == entry.is_symlink
            && self.is_executable == entry.is_executable
            && self.hidden == entry.hidden
            && self.size == entry.size
            && self.modified_ms == entry.modified_ms
    }

    pub(super) fn from_entry(entry: &DirEntry, kind: u8) -> Self {
        Self {
            display_name: entry.display_name.clone(),
            kind,
            is_dir: entry.is_dir,
            is_symlink: entry.is_symlink,
            is_executable: entry.is_executable,
            hidden: entry.hidden,
            size: entry.size,
            modified_ms: entry.modified_ms,
        }
    }
}

pub(crate) struct RowTextEntry {
    pub(crate) identity: RowTextIdentity,
    pub(crate) size_text: String,
    pub(crate) modified_text: String,
    pub(crate) last_used: u64,
}

pub(crate) struct MetaWidthsCache {
    pub(crate) rows_revision: u64,
    pub(crate) meta_size_bits: u64,
    pub(crate) show_size: bool,
    pub(crate) show_modified: bool,
    pub(crate) widths: (f64, f64, f64),
}

pub(crate) struct PathSegmentsCache {
    pub(crate) path: String,
    pub(crate) bases: Vec<BreadcrumbBase>,
    pub(crate) content_width: f64,
}

pub(crate) struct PreviewFrameCache {
    pub(crate) owner: u64,
    pub(crate) index: usize,
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) surface: Rc<ImageSurface>,
}

/// Per-window caches for row metadata and measured column widths. Scroll
/// frames reuse the same entries while only newly visible rows render.
#[derive(Default)]
pub(crate) struct BrowserRenderCache {
    pub(crate) meta: Option<MetaWidthsCache>,
    pub(crate) path_segments: Option<PathSegmentsCache>,
    pub(crate) icon_cell: Option<(u64, f64, f64)>,
    pub(crate) icon_bounds: Option<(u64, HashMap<String, IconInkBounds>)>,
    pub(crate) preview_frame: Option<PreviewFrameCache>,
    pub(crate) row_texts: HashMap<String, RowTextEntry>,
    pub(crate) row_clock: u64,
    #[cfg(test)]
    pub(crate) meta_builds: u64,
    #[cfg(test)]
    pub(crate) path_segment_builds: u64,
    #[cfg(test)]
    pub(crate) path_drawn_segments: u64,
    #[cfg(test)]
    pub(crate) row_text_builds: u64,
    #[cfg(test)]
    pub(crate) icon_bounds_builds: u64,
}

impl BrowserRenderCache {
    pub(super) fn row_texts_mut(&mut self, entry: &DirEntry) -> &RowTextEntry {
        let kind = match entry.kind {
            crate::fs::EntryKind::File => 0u8,
            crate::fs::EntryKind::Directory => 1,
            crate::fs::EntryKind::Symlink => 2,
            crate::fs::EntryKind::Other => 3,
        };
        self.row_clock = self.row_clock.wrapping_add(1);
        let clock = self.row_clock;
        let path = entry.path.as_str();
        if self
            .row_texts
            .get(path)
            .is_some_and(|value| value.identity.matches(entry, kind))
        {
            let value = self
                .row_texts
                .get_mut(path)
                .expect("row text entry checked");
            value.last_used = clock;
            return value;
        }
        if !self.row_texts.contains_key(path)
            && self.row_texts.len() >= ROW_TEXT_CACHE_CAP
            && let Some(oldest) = self
                .row_texts
                .iter()
                .min_by_key(|(_, value)| value.last_used)
                .map(|(key, _)| key.clone())
        {
            self.row_texts.remove(&oldest);
        }
        let size_text = listing_size_text(entry);
        let modified_text = listing_modified_text(entry);
        #[cfg(test)]
        {
            self.row_text_builds += 1;
        }
        self.row_texts.insert(
            entry.path.clone(),
            RowTextEntry {
                identity: RowTextIdentity::from_entry(entry, kind),
                size_text,
                modified_text,
                last_used: clock,
            },
        );
        self.row_texts.get(path).expect("row text entry inserted")
    }
}
