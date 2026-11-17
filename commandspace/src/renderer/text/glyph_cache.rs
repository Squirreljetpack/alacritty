use std::collections::HashMap;

use ahash::RandomState;
use crossfont::{
    Error as RasterizerError, FontDesc, FontKey, GlyphKey, Metrics, Rasterize, RasterizedGlyph,
    Rasterizer, Size, Slant, Style, Weight,
};
use log::{error, info};
use unicode_width::UnicodeWidthChar;

use crate::config::font::{Font, FontDescription};
use crate::config::types::Delta;
use crate::gl::types::*;

use super::builtin_font;

/// `LoadGlyph` allows for copying a rasterized glyph into graphics memory.
pub trait LoadGlyph {
    /// Load the rasterized glyph into GPU memory.
    fn load_glyph(&mut self, rasterized: &RasterizedGlyph) -> Glyph;

    /// Clear any state accumulated from previous loaded glyphs.
    ///
    /// This can, for instance, be used to reset the texture Atlas.
    fn clear(&mut self);
}

#[derive(Copy, Clone, Debug)]
pub struct Glyph {
    pub tex_id: GLuint,
    pub multicolor: bool,
    pub top: i16,
    pub left: i16,
    pub width: i16,
    pub height: i16,
    pub uv_bot: f32,
    pub uv_left: f32,
    pub uv_width: f32,
    pub uv_height: f32,
    pub advance: i16,
}

/// Whether `zerowidth` turns its cell into a cluster that must be shaped as a whole.
///
/// Simple combining diacritics are overlaid onto the base character, but sequences which the
/// font has to shape (or which pick a presentation) have to be rasterized in one piece.
pub fn needs_cluster_shaping(zerowidth: &[char]) -> bool {
    zerowidth.iter().any(|character| {
        matches!(
            character,
            '\u{200D}'                    // Zero width joiner
                | '\u{1F1E6}'..='\u{1F1FF}' // Regional indicators (flags)
                | '\u{FE0E}' | '\u{FE0F}' // Variation selectors 15 (text) / 16 (emoji)
                | '\u{1F3FB}'..='\u{1F3FF}' // Fitzpatrick skin tone modifiers
                | '\u{FF9E}' | '\u{FF9F}' // Halfwidth katakana voiced marks
                | '\u{20E3}'               // Combining enclosing keycap
                | '\u{E0020}'..='\u{E007F}' // Tags (subdivision flag sequences)
        )
    })
}

/// Font, size and cell span identifying the clusters sharing a shaped glyph.
type ClusterKey = (FontKey, Size, u8);

/// Cluster glyphs of a single font, size and cell span, keyed by their text.
type ClusterGlyphs = HashMap<Box<str>, Glyph, RandomState>;

/// Naïve glyph cache.
///
/// Single code points are keyed by [`GlyphKey`], while clusters which have to be shaped as a
/// whole are keyed by the font face, the size, the number of cells they span, and their text.
pub struct GlyphCache {
    /// Cache of buffered glyphs.
    cache: HashMap<GlyphKey, Glyph, RandomState>,

    /// Cache of buffered cluster glyphs, grouped by the font, size and span of their cluster.
    cluster_cache: HashMap<ClusterKey, ClusterGlyphs, RandomState>,

    /// Rasterizer for loading new glyphs.
    rasterizer: Rasterizer,

    /// Regular font.
    pub font_key: FontKey,

    /// Bold font.
    pub bold_key: FontKey,

    /// Italic font.
    pub italic_key: FontKey,

    /// Bold italic font.
    pub bold_italic_key: FontKey,

    /// Font size.
    pub font_size: crossfont::Size,

    /// Font offset.
    font_offset: Delta<i8>,

    /// Glyph offset.
    glyph_offset: Delta<i8>,

    /// Font metrics.
    metrics: Metrics,

    /// Whether to use the built-in font for box drawing characters.
    builtin_box_drawing: bool,

    /// Tab regular font.
    pub tab_font_key: FontKey,

    /// Tab font size.
    pub tab_font_size: crossfont::Size,

    /// Tab font metrics.
    pub tab_font_metrics: Metrics,

    /// Cache of proportional character advances for tab font.
    pub tab_advance_cache: HashMap<char, f32, RandomState>,

    #[cfg(target_os = "macos")]
    pub ct_tab_font: Option<core_text::font::CTFont>,
}

#[cfg(target_os = "macos")]
type CGGlyph = u16;
#[cfg(target_os = "macos")]
type CFIndex = isize;
#[cfg(target_os = "macos")]
type UniChar = u16;

#[cfg(target_os = "macos")]
#[link(name = "CoreText", kind = "framework")]
unsafe extern "C" {
    fn CTFontGetGlyphsForCharacters(
        font: *const std::ffi::c_void,
        characters: *const UniChar,
        glyphs: *mut CGGlyph,
        count: CFIndex,
    ) -> bool;
    fn CTFontGetAdvancesForGlyphs(
        font: *const std::ffi::c_void,
        orientation: u32,
        glyphs: *const CGGlyph,
        advances: *mut [f64; 2],
        count: CFIndex,
    ) -> f64;
}

impl GlyphCache {
    #[cfg(target_os = "macos")]
    fn load_ct_tab_font(size: crossfont::Size) -> Option<core_text::font::CTFont> {
        use core_text::font::new_from_name;
        let pt = size.as_pt() as f64;
        new_from_name(".AppleSystemUIFont", pt)
            .or_else(|_| new_from_name("Helvetica Neue", pt))
            .or_else(|_| new_from_name("Menlo", pt))
            .ok()
    }

    pub fn new(
        mut rasterizer: Rasterizer,
        font: &Font,
        tab_font_size: crossfont::Size,
    ) -> Result<GlyphCache, crossfont::Error> {
        let (regular, bold, italic, bold_italic) = Self::compute_font_keys(font, &mut rasterizer)?;

        let metrics = GlyphCache::load_font_metrics(&mut rasterizer, font, regular)?;

        let (tab_font_key, tab_font_metrics) =
            Self::load_tab_font(&mut rasterizer, tab_font_size, regular, metrics);

        Ok(Self {
            cache: Default::default(),
            cluster_cache: Default::default(),
            rasterizer,
            font_size: font.size(),
            font_key: regular,
            bold_key: bold,
            italic_key: italic,
            bold_italic_key: bold_italic,
            font_offset: font.offset,
            glyph_offset: font.glyph_offset,
            metrics,
            builtin_box_drawing: font.builtin_box_drawing,
            tab_font_key,
            tab_font_size,
            tab_font_metrics,
            tab_advance_cache: Default::default(),
            #[cfg(target_os = "macos")]
            ct_tab_font: Self::load_ct_tab_font(tab_font_size),
        })
    }

    /// Load system UI font for tab labels and compute its metrics.
    fn load_tab_font(
        rasterizer: &mut Rasterizer,
        size: crossfont::Size,
        fallback_key: FontKey,
        fallback_metrics: Metrics,
    ) -> (FontKey, Metrics) {
        #[cfg(target_os = "macos")]
        let tab_font_name = ".AppleSystemUIFont";
        #[cfg(not(target_os = "macos"))]
        let tab_font_name = "sans-serif";

        let tab_desc = FontDesc::new(
            tab_font_name.to_string(),
            Style::Description { slant: Slant::Normal, weight: Weight::Normal },
        );
        let tab_font_key = rasterizer.load_font(&tab_desc, size).unwrap_or(fallback_key);
        let tab_font_metrics =
            Self::load_custom_metrics(rasterizer, tab_font_key, size).unwrap_or(fallback_metrics);

        (tab_font_key, tab_font_metrics)
    }

    fn load_custom_metrics(
        rasterizer: &mut Rasterizer,
        key: FontKey,
        size: crossfont::Size,
    ) -> Result<Metrics, crossfont::Error> {
        let _ = rasterizer.get_glyph(GlyphKey { font_key: key, character: 'm', size });
        rasterizer.metrics(key, size)
    }

    /// Get horizontal pixel advance for a tab font character.
    #[inline]
    pub fn get_tab_glyph_advance(&mut self, character: char) -> f32 {
        if let Some(&adv) = self.tab_advance_cache.get(&character) {
            return adv;
        }

        let adv = self.compute_tab_glyph_advance(character);
        self.tab_advance_cache.insert(character, adv);
        adv
    }

    fn compute_tab_glyph_advance(&mut self, character: char) -> f32 {
        #[cfg(target_os = "macos")]
        if let Some(ref ct_font) = self.ct_tab_font {
            use core_foundation::base::TCFType;
            let mut buffer = [0u16; 2];
            let encoded = character.encode_utf16(&mut buffer);
            let mut glyphs = [0 as CGGlyph; 2];
            unsafe {
                if CTFontGetGlyphsForCharacters(
                    ct_font.as_CFTypeRef() as *const _,
                    encoded.as_ptr(),
                    glyphs.as_mut_ptr(),
                    encoded.len() as isize,
                ) {
                    let adv = CTFontGetAdvancesForGlyphs(
                        ct_font.as_CFTypeRef() as *const _,
                        0,
                        &glyphs[0],
                        std::ptr::null_mut(),
                        1,
                    );
                    if adv > 0.0 {
                        return adv as f32;
                    }
                }
            }
        }

        // Cross-platform fallback when not on macOS or if CoreText lookup fails.
        // crossfont does not compute advances for proportional fonts.
        let key = GlyphKey { font_key: self.tab_font_key, size: self.tab_font_size, character };
        if let Ok(rasterized) = self.rasterizer.get_glyph(key) {
            if rasterized.advance.0 > 0 {
                return rasterized.advance.0 as f32;
            }
            if rasterized.width > 0 {
                return (rasterized.width + rasterized.left.max(0) + 2).max(4) as f32;
            }
        }

        if character == ' ' {
            (self.tab_font_metrics.average_advance as f32 * 0.5).round().max(4.0)
        } else {
            self.tab_font_metrics.average_advance as f32
        }
    }

    /// Measure pixel width of text rendered with the tab font.
    pub fn measure_tab_text(&mut self, text: &str) -> f32 {
        text.chars().map(|ch| self.get_tab_glyph_advance(ch)).sum()
    }

    /// Truncate text with ellipsis "…" to fit within `max_width` pixels.
    pub fn truncate_tab_text(&mut self, text: &str, max_width: f32) -> String {
        let full_width = self.measure_tab_text(text);
        if full_width <= max_width {
            return text.to_string();
        }
        let ellipsis = "…";
        let ellipsis_w = self.measure_tab_text(ellipsis);
        let avail = (max_width - ellipsis_w).max(0.0);
        let mut cur_w = 0.0;
        let mut result = String::new();
        for ch in text.chars() {
            let ch_w = self.get_tab_glyph_advance(ch);
            if cur_w + ch_w > avail {
                break;
            }
            cur_w += ch_w;
            result.push(ch);
        }
        result.push_str(ellipsis);
        result
    }

    /// Generate renderable cells for proportional text using the dedicated system tab font.
    pub fn push_tab_text_cells(
        &mut self,
        start_x: f32,
        fg: crate::display::color::Rgb,
        bg: crate::display::color::Rgb,
        bg_alpha: f32,
        text: &str,
        cells: &mut Vec<crate::display::content::RenderableCell>,
    ) {
        use alacritty_terminal::index::{Column, Point};
        use alacritty_terminal::term::cell::Flags;

        let mut cur_x = start_x;
        for character in text.chars() {
            let col = cur_x.round().max(0.0) as usize;
            let advance = self.get_tab_glyph_advance(character);

            cells.push(crate::display::content::RenderableCell {
                point: Point::new(0, Column(col)),
                character,
                extra: None,
                flags: Flags::empty(),
                bg_alpha,
                fg,
                bg,
                underline: fg,
            });

            cur_x += advance;
        }
    }

    // Load font metrics and adjust for glyph offset.
    fn load_font_metrics(
        rasterizer: &mut Rasterizer,
        font: &Font,
        key: FontKey,
    ) -> Result<Metrics, crossfont::Error> {
        // Need to load at least one glyph for the face before calling metrics.
        // The glyph requested here ('m' at the time of writing) has no special
        // meaning.
        rasterizer.get_glyph(GlyphKey { font_key: key, character: 'm', size: font.size() })?;

        let mut metrics = rasterizer.metrics(key, font.size())?;
        metrics.strikeout_position += font.glyph_offset.y as f32;
        Ok(metrics)
    }

    fn load_glyphs_for_font<L: LoadGlyph>(&mut self, font: FontKey, loader: &mut L) {
        let size = self.font_size;

        // Cache all ascii characters.
        for i in 32u8..=126u8 {
            self.get(GlyphKey { font_key: font, character: i as char, size }, loader, true);
        }
    }

    /// Computes font keys for (Regular, Bold, Italic, Bold Italic).
    fn compute_font_keys(
        font: &Font,
        rasterizer: &mut Rasterizer,
    ) -> Result<(FontKey, FontKey, FontKey, FontKey), crossfont::Error> {
        let size = font.size();

        // Load regular font.
        let regular_desc = Self::make_desc(font.normal(), Slant::Normal, Weight::Normal);

        let regular = Self::load_regular_font(rasterizer, &regular_desc, size)?;

        // Helper to load a description if it is not the `regular_desc`.
        let mut load_or_regular = |desc: FontDesc| {
            if desc == regular_desc {
                regular
            } else {
                rasterizer.load_font(&desc, size).unwrap_or(regular)
            }
        };

        // Load bold font.
        let bold_desc = Self::make_desc(&font.bold(), Slant::Normal, Weight::Bold);

        let bold = load_or_regular(bold_desc);

        // Load italic font.
        let italic_desc = Self::make_desc(&font.italic(), Slant::Italic, Weight::Normal);

        let italic = load_or_regular(italic_desc);

        // Load bold italic font.
        let bold_italic_desc = Self::make_desc(&font.bold_italic(), Slant::Italic, Weight::Bold);

        let bold_italic = load_or_regular(bold_italic_desc);

        Ok((regular, bold, italic, bold_italic))
    }

    fn load_regular_font(
        rasterizer: &mut Rasterizer,
        description: &FontDesc,
        size: Size,
    ) -> Result<FontKey, crossfont::Error> {
        match rasterizer.load_font(description, size) {
            Ok(font) => Ok(font),
            Err(err) => {
                error!("{err}");

                let fallback_desc =
                    Self::make_desc(Font::default().normal(), Slant::Normal, Weight::Normal);
                rasterizer.load_font(&fallback_desc, size)
            },
        }
    }

    fn make_desc(desc: &FontDescription, slant: Slant, weight: Weight) -> FontDesc {
        let style = if let Some(ref spec) = desc.style {
            Style::Specific(spec.to_owned())
        } else {
            Style::Description { slant, weight }
        };
        FontDesc::new(desc.family.clone(), style)
    }

    /// Get a glyph from the font.
    ///
    /// If the glyph has never been loaded before, it will be rasterized and inserted into the
    /// cache.
    ///
    /// # Errors
    ///
    /// This will fail when the glyph could not be rasterized. Usually this is due to the glyph
    /// not being present in any font.
    pub fn get<L>(&mut self, glyph_key: GlyphKey, loader: &mut L, show_missing: bool) -> Glyph
    where
        L: LoadGlyph + ?Sized,
    {
        self.get_with_metrics(
            glyph_key,
            loader,
            self.metrics,
            self.glyph_offset,
            self.builtin_box_drawing,
            show_missing,
        )
    }

    /// Move a rasterized glyph into the coordinate system of its cell.
    fn position_glyph(
        mut glyph: RasterizedGlyph,
        metrics: Metrics,
        glyph_offset: Delta<i8>,
    ) -> RasterizedGlyph {
        glyph.left += i32::from(glyph_offset.x);
        glyph.top += i32::from(glyph_offset.y);
        glyph.top -= metrics.descent as i32;

        glyph
    }

    /// Load a glyph using the metrics and offset for the font that produced it.
    fn load_glyph_with_metrics<L>(
        &self,
        loader: &mut L,
        glyph: RasterizedGlyph,
        metrics: Metrics,
        glyph_offset: Delta<i8>,
    ) -> Glyph
    where
        L: LoadGlyph + ?Sized,
    {
        let mut glyph = Self::position_glyph(glyph, metrics, glyph_offset);

        // The metrics of zero-width characters are based on rendering
        // the character after the current cell, with the anchor at the
        // right side of the preceding character. Since we render the
        // zero-width characters inside the preceding character, the
        // anchor has been moved to the right by one cell.
        if glyph.character.width() == Some(0) {
            glyph.left += metrics.average_advance as i32;
        }

        // Add glyph to cache.
        loader.load_glyph(&glyph)
    }

    /// Load a shaped cluster glyph, using the grid font's metrics and offset.
    ///
    /// Shaped clusters are laid out for their cells by the backend, so the zero-width anchor
    /// shift of individual combining characters does not apply to them.
    fn load_cluster_glyph<L>(&self, loader: &mut L, glyph: RasterizedGlyph) -> Glyph
    where
        L: LoadGlyph + ?Sized,
    {
        let glyph = Self::position_glyph(glyph, self.metrics, self.glyph_offset);
        loader.load_glyph(&glyph)
    }

    /// Get a glyph for a multi-codepoint cluster, shaped as a whole.
    ///
    /// Clusters are shaped by the rasterizer, so ligatures, emoji sequences and variation
    /// selectors are rasterized as one glyph instead of overlapping code points.
    pub fn get_cluster<L>(
        &mut self,
        font_key: FontKey,
        cluster: &str,
        expected_cells: u8,
        loader: &mut L,
    ) -> Glyph
    where
        L: LoadGlyph + ?Sized,
    {
        let cache_key = (font_key, self.font_size, expected_cells);

        let cached = self.cluster_cache.get(&cache_key).and_then(|glyphs| glyphs.get(cluster));
        if let Some(glyph) = cached {
            return *glyph;
        }

        let rasterized =
            self.rasterizer.get_cluster_glyph(cluster, font_key, self.font_size, expected_cells);

        let glyph = match rasterized {
            Ok(rasterized) => self.load_cluster_glyph(loader, rasterized),
            Err(err) => {
                error!("Failed to shape cluster {cluster:?}: {err}");

                let missing_key = GlyphKey { font_key, size: self.font_size, character: '\0' };
                self.get(missing_key, loader, true)
            },
        };

        *self.cluster_cache.entry(cache_key).or_default().entry(cluster.into()).or_insert(glyph)
    }

    /// Get a glyph from the dedicated tab font.
    pub fn get_tab<L>(&mut self, glyph_key: GlyphKey, loader: &mut L) -> Glyph
    where
        L: LoadGlyph + ?Sized,
    {
        self.get_with_metrics(
            glyph_key,
            loader,
            self.tab_font_metrics,
            Delta::default(),
            false,
            true,
        )
    }

    fn get_with_metrics<L>(
        &mut self,
        glyph_key: GlyphKey,
        loader: &mut L,
        metrics: Metrics,
        glyph_offset: Delta<i8>,
        builtin_box_drawing: bool,
        show_missing: bool,
    ) -> Glyph
    where
        L: LoadGlyph + ?Sized,
    {
        // Try to load glyph from cache.
        if let Some(glyph) = self.cache.get(&glyph_key) {
            return *glyph;
        }

        let rasterized = builtin_box_drawing
            .then(|| {
                builtin_font::builtin_glyph(
                    glyph_key.character,
                    &self.metrics,
                    &self.font_offset,
                    &self.glyph_offset,
                )
            })
            .flatten()
            .map_or_else(|| self.rasterizer.get_glyph(glyph_key), Ok);

        let glyph = match rasterized {
            Ok(rasterized) => {
                self.load_glyph_with_metrics(loader, rasterized, metrics, glyph_offset)
            },
            Err(RasterizerError::MissingGlyph(rasterized)) if show_missing => {
                let missing_key = GlyphKey { character: '\0', ..glyph_key };
                if let Some(glyph) = self.cache.get(&missing_key) {
                    *glyph
                } else {
                    let glyph =
                        self.load_glyph_with_metrics(loader, rasterized, metrics, glyph_offset);
                    self.cache.insert(missing_key, glyph);
                    glyph
                }
            },
            Err(_) => {
                self.load_glyph_with_metrics(loader, Default::default(), metrics, glyph_offset)
            },
        };

        *self.cache.entry(glyph_key).or_insert(glyph)
    }

    /// Reset currently cached data in both GL and the registry to default state.
    pub fn reset_glyph_cache<L: LoadGlyph>(&mut self, loader: &mut L) {
        loader.clear();
        self.cache = Default::default();
        self.cluster_cache = Default::default();

        self.load_common_glyphs(loader);
    }

    /// Update the inner font size.
    ///
    /// NOTE: To reload the renderers's fonts [`Self::reset_glyph_cache`] should be called
    /// afterwards.
    pub fn update_font_size(&mut self, font: &Font) -> Result<(), crossfont::Error> {
        // Update dpi scaling.
        self.font_offset = font.offset;
        self.glyph_offset = font.glyph_offset;

        // Recompute font keys.
        let (regular, bold, italic, bold_italic) =
            Self::compute_font_keys(font, &mut self.rasterizer)?;

        let metrics = GlyphCache::load_font_metrics(&mut self.rasterizer, font, regular)?;

        info!("Font size changed to {:?} px", font.size().as_px());

        self.font_size = font.size();
        self.font_key = regular;
        self.bold_key = bold;
        self.italic_key = italic;
        self.bold_italic_key = bold_italic;
        self.metrics = metrics;
        self.builtin_box_drawing = font.builtin_box_drawing;

        Ok(())
    }

    /// Update the dedicated tab font size and metrics.
    pub fn update_tab_font_size(&mut self, size: crossfont::Size) -> Result<(), crossfont::Error> {
        let (tab_font_key, tab_font_metrics) =
            Self::load_tab_font(&mut self.rasterizer, size, self.font_key, self.metrics);

        self.tab_font_key = tab_font_key;
        self.tab_font_size = size;
        self.tab_font_metrics = tab_font_metrics;
        self.tab_advance_cache.clear();
        #[cfg(target_os = "macos")]
        {
            self.ct_tab_font = Self::load_ct_tab_font(size);
        }
        Ok(())
    }

    pub fn font_metrics(&self) -> crossfont::Metrics {
        self.metrics
    }

    /// Prefetch glyphs that are almost guaranteed to be loaded anyways.
    pub fn load_common_glyphs<L: LoadGlyph>(&mut self, loader: &mut L) {
        self.load_glyphs_for_font(self.font_key, loader);
        self.load_glyphs_for_font(self.bold_key, loader);
        self.load_glyphs_for_font(self.italic_key, loader);
        self.load_glyphs_for_font(self.bold_italic_key, loader);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cluster_shaping_detection() {
        // Complex sequences are shaped as a whole.
        for zerowidth in [
            vec!['\u{200D}', '\u{1F469}'],               // ZWJ
            vec!['\u{1F1E9}', '\u{1F1EA}'],              // Regional indicators
            vec!['\u{FE0E}'],                            // VS15
            vec!['\u{FE0F}'],                            // VS16
            vec!['\u{1F3FB}'],                           // Fitzpatrick skin tone
            vec!['\u{FF9E}'],                            // Halfwidth katakana voiced mark
            vec!['\u{FF9F}'],                            // Halfwidth katakana semi-voiced mark
            vec!['\u{20E3}'],                            // Keycap
            vec!['\u{0301}', '\u{FE0F}'],                // Simple diacritic next to VS16
            vec!['\u{E0067}', '\u{E0062}', '\u{E007F}'], // Subdivision flag tag sequence
        ] {
            assert!(needs_cluster_shaping(&zerowidth), "{zerowidth:?} should be shaped");
        }

        // Single code points are overlaid onto the base character instead.
        for zerowidth in [
            vec![],
            vec!['\u{0301}'],
            vec!['\u{0301}', '\u{0327}'],
            vec!['\u{1F1E5}'],
            vec!['\u{1F3FA}'],
            vec!['\u{FF9D}'],
            vec!['\u{20E2}'],
            vec!['\u{E001F}'],
            vec!['\u{E0080}'],
        ] {
            assert!(!needs_cluster_shaping(&zerowidth), "{zerowidth:?} should not be shaped");
        }
    }

    #[test]
    fn test_tab_font_advance() {
        let rasterizer = Rasterizer::new().unwrap();
        let font = Font::default();
        let tab_size = crossfont::Size::new(13.0);
        let mut glyph_cache = GlyphCache::new(rasterizer, &font, tab_size).unwrap();

        for ch in "Commandspace".chars() {
            let adv = glyph_cache.get_tab_glyph_advance(ch);
            assert!(adv > 0.0, "advance for '{ch}' should be positive, got {adv}");
        }

        let close_adv = glyph_cache.get_tab_glyph_advance('×');
        assert!(close_adv > 0.0, "advance for '×' should be positive, got {close_adv}");

        let text_w = glyph_cache.measure_tab_text("Commandspace");
        assert!(text_w > 50.0, "measured width should be > 50px, got {text_w}");

        let truncated = glyph_cache.truncate_tab_text("Commandspace", 40.0);
        assert!(truncated.ends_with('…'), "should truncate with ellipsis: {truncated}");
    }
}
