//! This module implements the logic to manage graphic items included in a
//! [`Grid`](crate::grid::Grid) instance.
//!
//! The module is protocol agnostic: it stores decoded pixel data, tracks
//! per-cell references to textures and keeps the queues used to keep the
//! renderer in sync. Protocol specific state (parsers, palettes) lives in the
//! submodules ([`sixel`] today), and rendering lives in the display layer.

pub mod sixel;

use std::collections::HashSet;
use std::mem;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

#[cfg(feature = "serde")]
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use parking_lot::Mutex;
use smallvec::SmallVec;

use crate::event::EventListener;
use crate::grid::Dimensions;
use crate::index::{Column, Line};
use crate::term::Term;
use crate::vte::ansi::Handler;

/// Max allowed dimensions (width, height) for the graphic, in pixels.
pub const MAX_GRAPHIC_DIMENSIONS: [usize; 2] = [4096, 4096];

/// Max. number of graphics stored in a single cell.
const MAX_GRAPHICS_PER_CELL: usize = 20;

/// Max. number of bytes kept in the pending queue of a single terminal.
///
/// A single graphic at [`MAX_GRAPHIC_DIMENSIONS`] with an alpha channel uses
/// exactly this many bytes, so a legal graphic always fits.
pub const MAX_PENDING_BYTES: usize = MAX_GRAPHIC_DIMENSIONS[0] * MAX_GRAPHIC_DIMENSIONS[1] * 4;

/// Counter for graphic identifiers.
///
/// Ids must be unique across every terminal in the process, because a single
/// renderer (window) shares its texture cache between all of its tabs.
static NEXT_GRAPHIC_ID: AtomicU64 = AtomicU64::new(0);

/// Generate a new graphic identifier.
fn next_graphic_id() -> GraphicId {
    GraphicId(NEXT_GRAPHIC_ID.fetch_add(1, Ordering::Relaxed))
}

/// Unique identifier for every graphic added to a grid.
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[derive(Eq, PartialEq, Clone, Debug, Copy, Hash, PartialOrd, Ord)]
pub struct GraphicId(u64);

/// Reference to a texture stored in the display.
///
/// When all references to a single texture are removed, its identifier is
/// added to the remove queue.
#[derive(Clone, Debug)]
pub struct TextureRef {
    /// Graphic identifier.
    pub id: GraphicId,

    /// Width, in pixels, of the graphic.
    pub width: u16,

    /// Height, in pixels, of the graphic.
    pub height: u16,

    /// Width, in pixels, of the cell when the graphic was inserted.
    pub cell_width: usize,

    /// Height, in pixels, of the cell when the graphic was inserted.
    pub cell_height: usize,

    /// Queue to track removed references.
    pub texture_operations: Weak<Mutex<Vec<TextureOperation>>>,
}

impl PartialEq for TextureRef {
    fn eq(&self, t: &Self) -> bool {
        // Ignore texture_operations.
        self.id == t.id
    }
}

impl Eq for TextureRef {}

impl Drop for TextureRef {
    fn drop(&mut self) {
        if let Some(texture_operations) = self.texture_operations.upgrade() {
            texture_operations.lock().push(TextureOperation::Remove(self.id));
        }
    }
}

/// A list of graphics in a single cell.
pub type GraphicsCell = SmallVec<[GraphicCell; 1]>;

/// Graphic data stored in a single cell.
#[derive(Clone, Debug)]
pub struct GraphicCell {
    /// Texture to draw the graphic in this cell.
    pub texture: Arc<TextureRef>,

    /// Offset in the x direction.
    pub offset_x: u16,

    /// Offset in the y direction.
    pub offset_y: u16,

    /// Queue to track empty subregions.
    pub texture_operations: Weak<Mutex<Vec<TextureOperation>>>,
}

impl PartialEq for GraphicCell {
    fn eq(&self, c: &Self) -> bool {
        // Ignore texture_operations.
        self.texture == c.texture && self.offset_x == c.offset_x && self.offset_y == c.offset_y
    }
}

impl Eq for GraphicCell {}

impl Drop for GraphicCell {
    fn drop(&mut self) {
        if let Some(texture_operations) = self.texture_operations.upgrade() {
            let tex_op = TextureOperation::ClearSubregion(ClearSubregion {
                id: self.texture.id,
                x: self.offset_x,
                y: self.offset_y,
            });

            texture_operations.lock().push(tex_op);
        }
    }
}

#[cfg(feature = "serde")]
#[derive(Serialize, Deserialize)]
struct GraphicCellSerde {
    texture: GraphicId,
    offset_x: u16,
    offset_y: u16,
    tex_width: u16,
    tex_height: u16,
    tex_cell_width: usize,
    tex_cell_height: usize,
}

#[cfg(feature = "serde")]
impl<'de> Deserialize<'de> for GraphicCell {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let data = GraphicCellSerde::deserialize(deserializer)?;

        let dummy_queue = Arc::new(Mutex::new(Vec::new()));

        let texture = TextureRef {
            id: data.texture,
            width: data.tex_width,
            height: data.tex_height,
            cell_width: data.tex_cell_width,
            cell_height: data.tex_cell_height,
            texture_operations: Arc::downgrade(&dummy_queue),
        };

        let graphic_cell = GraphicCell {
            texture: Arc::new(texture),
            offset_x: data.offset_x,
            offset_y: data.offset_y,
            texture_operations: Arc::downgrade(&dummy_queue),
        };

        Ok(graphic_cell)
    }
}

#[cfg(feature = "serde")]
impl Serialize for GraphicCell {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let data = GraphicCellSerde {
            texture: self.texture.id,
            offset_x: self.offset_x,
            offset_y: self.offset_y,
            tex_width: self.texture.width,
            tex_height: self.texture.height,
            tex_cell_width: self.texture.cell_width,
            tex_cell_height: self.texture.cell_height,
        };

        data.serialize(serializer)
    }
}

impl GraphicCell {
    /// Graphic identifier of the texture in this cell.
    #[inline]
    pub fn graphic_id(&self) -> GraphicId {
        self.texture.id
    }
}

/// Specifies the format of the pixel data.
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[derive(Eq, PartialEq, Clone, Debug, Copy)]
pub enum ColorType {
    /// 3 bytes per pixel (red, green, blue).
    Rgb,

    /// 4 bytes per pixel (red, green, blue, alpha).
    Rgba,
}

/// Defines a single graphic read from the PTY.
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[derive(Eq, PartialEq, Clone, Debug)]
pub struct GraphicData {
    /// Graphics identifier.
    pub id: GraphicId,

    /// Width, in pixels, of the graphic.
    pub width: usize,

    /// Height, in pixels, of the graphic.
    pub height: usize,

    /// Color type of the pixels.
    pub color_type: ColorType,

    /// Pixels data.
    pub pixels: Vec<u8>,

    /// Indicate if there are no transparent pixels.
    pub is_opaque: bool,

    /// Width of a cell when the graphic was inserted.
    ///
    /// Filled by [`insert_graphic`]; decoders leave it as `0`. The renderer
    /// must scale and clear the texture with these metrics instead of the
    /// current window size, since the renderer may only see the graphic much
    /// later (e.g. when switching to a background tab after a font change).
    pub cell_width: u16,

    /// Height of a cell when the graphic was inserted.
    pub cell_height: u16,
}

impl GraphicData {
    /// Check if the image may contain transparent pixels. If it returns
    /// `false`, it is guaranteed that there are no transparent pixels.
    #[inline]
    pub fn maybe_transparent(&self) -> bool {
        !self.is_opaque && self.color_type == ColorType::Rgba
    }

    /// Check if all pixels under a region are opaque.
    ///
    /// If the region exceeds the boundaries of the image it is considered as
    /// not filled.
    pub fn is_filled(&self, x: usize, y: usize, width: usize, height: usize) -> bool {
        // If there are pixels outside the picture we assume that the region is
        // not filled.
        if x + width >= self.width || y + height >= self.height {
            return false;
        }

        // Don't check actual pixels if the image does not contain an alpha
        // channel.
        if !self.maybe_transparent() {
            return true;
        }

        debug_assert!(self.color_type == ColorType::Rgba);

        for offset_y in y..y + height {
            let offset = offset_y * self.width * 4;
            let row = &self.pixels[offset..offset + width * 4];

            if row.chunks_exact(4).any(|pixel| pixel.last() != Some(&255)) {
                return false;
            }
        }

        true
    }
}

/// Operation to clear a subregion in an existing graphic.
#[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
#[derive(Eq, PartialEq, Clone, Debug)]
pub struct ClearSubregion {
    /// Graphics identifier.
    pub id: GraphicId,

    /// X coordinate.
    pub x: u16,

    /// Y coordinate.
    pub y: u16,
}

/// Queues to add or to remove the textures in the display.
///
/// Guaranteed by [`Graphics::take_queues`]: an id in `remove_queue` never
/// appears in `pending` or `clear_subregions`.
#[derive(Default)]
pub struct UpdateQueues {
    /// Graphics read from the PTY.
    pub pending: Vec<GraphicData>,

    /// Graphics removed from the grid.
    pub remove_queue: Vec<GraphicId>,

    /// Subregions in a graphic to be clear.
    pub clear_subregions: Vec<ClearSubregion>,
}

/// Operations on the existing textures.
#[derive(Debug)]
pub enum TextureOperation {
    /// Remove a texture from the GPU.
    Remove(GraphicId),

    /// Clear a subregion.
    ClearSubregion(ClearSubregion),
}

/// Track changes in the grid to add or to remove graphics.
#[derive(Debug, Default)]
pub struct Graphics {
    /// New graphics, received from the PTY.
    pending: Vec<GraphicData>,

    /// Number of pixel bytes stored in `pending`.
    pending_bytes: usize,

    /// Set after warning once about the pending queue limit.
    pending_cap_warned: bool,

    /// Graphics removed from the grid.
    pub texture_operations: Arc<Mutex<Vec<TextureOperation>>>,

    /// Cell height in pixels.
    pub cell_height: f32,

    /// Cell width in pixels.
    pub cell_width: f32,
}

impl Graphics {
    /// Create a new instance, and initialize it with the dimensions of the
    /// window.
    pub fn new<S: Dimensions>(size: &S) -> Self {
        let mut graphics = Graphics::default();
        graphics.resize(size);
        graphics
    }

    /// Get queues to update graphics in the grid.
    ///
    /// If all queues are empty, it returns `None`.
    pub fn take_queues(&mut self) -> Option<UpdateQueues> {
        let mut texture_operations = mem::take(&mut *self.texture_operations.lock());

        if texture_operations.is_empty() && self.pending.is_empty() {
            return None;
        }

        let mut remove_queue = Vec::new();
        let mut clear_subregions = Vec::new();

        for operation in texture_operations.drain(..) {
            match operation {
                TextureOperation::Remove(id) => remove_queue.push(id),
                TextureOperation::ClearSubregion(cs) => clear_subregions.push(cs),
            }
        }

        let mut pending = mem::take(&mut self.pending);
        self.pending_bytes = 0;

        // A graphic that is dropped before its first draw is queued both as
        // pending pixel data and as a removal (and as clear subregions of its
        // own cells). Uploading it would leave a texture with no references;
        // removing it first makes those clear operations no-ops, so drop them
        // here.
        if !remove_queue.is_empty() {
            let removed: HashSet<GraphicId> = remove_queue.iter().copied().collect();
            pending.retain(|graphic| !removed.contains(&graphic.id));
            clear_subregions.retain(|subregion| !removed.contains(&subregion.id));
        }

        Some(UpdateQueues { pending, remove_queue, clear_subregions })
    }

    /// Update cell dimensions.
    pub fn resize<S: Dimensions>(&mut self, size: &S) {
        self.cell_height = size.cell_height();
        self.cell_width = size.cell_width();
    }

    /// Queue a graphic to be uploaded by the renderer.
    ///
    /// The oldest entries are evicted when the queue exceeds
    /// [`MAX_PENDING_BYTES`], so an unbounded stream of graphics (e.g. from a
    /// background tab, which is never drawn) cannot grow the queue without
    /// limit. The graphic being added is never evicted.
    fn push_pending(&mut self, graphic: GraphicData) {
        debug_assert!(graphic.pixels.len() <= MAX_PENDING_BYTES);

        while self.pending_bytes + graphic.pixels.len() > MAX_PENDING_BYTES
            && !self.pending.is_empty()
        {
            let oldest = self.pending.remove(0);
            self.pending_bytes -= oldest.pixels.len();

            if !self.pending_cap_warned {
                self.pending_cap_warned = true;
                log::warn!("Dropping pending graphics, queue limit reached");
            }
        }

        self.pending_bytes += graphic.pixels.len();
        self.pending.push(graphic);
    }
}

/// Placement policy for a graphic.
///
/// This describes where the graphic goes in relation to the grid, keeping the
/// insertion logic free of protocol/mode knowledge.
pub struct Placement {
    /// Scroll the grid when the graphic reaches the bottom, anchoring the
    /// graphic at the cursor position. If `false`, the graphic is anchored at
    /// the top-left corner of the grid and the grid never scrolls.
    pub scroll: bool,

    /// Where to leave the cursor after the graphic is placed.
    pub cursor: CursorMove,
}

/// Cursor position after a graphic is placed.
pub enum CursorMove {
    /// Move to the line after the graphic (linefeed + carriage return).
    NextLine,

    /// Move to the right of the graphic by this many columns.
    Right(usize),

    /// Leave the cursor untouched.
    None,
}

/// Insert a decoded graphic in the grid, following the given placement.
///
/// The graphic is tiled over the cells it covers: every covered cell gets a
/// reference to the texture and the pixel offset of its top-left corner. Cells
/// that are fully filled by an opaque graphic are replaced, which erases any
/// text under them.
pub(crate) fn insert_graphic<L: EventListener>(
    term: &mut Term<L>,
    graphic: GraphicData,
    placement: Placement,
) {
    let cell_width = term.graphics.cell_width as usize;
    let cell_height = term.graphics.cell_height as usize;

    // Tiling below divides by the cell metrics, and scaling transparent
    // graphics needs them to be meaningful. Production callers provide them
    // through the `Dimensions` implementation.
    if cell_width == 0 || cell_height == 0 {
        log::warn!("Cannot insert graphic: cell dimensions are not set");
        return;
    }

    if graphic.width > MAX_GRAPHIC_DIMENSIONS[0]
        || graphic.height > MAX_GRAPHIC_DIMENSIONS[1]
        || graphic.width == 0
        || graphic.height == 0
    {
        return;
    }

    // A single graphic must always fit in the queue; reject it before it takes
    // an identifier and leaves references in the grid.
    if graphic.pixels.len() > MAX_PENDING_BYTES {
        log::warn!("Cannot insert graphic: bigger than the pending queue limit");
        return;
    }

    let width = graphic.width as u16;
    let height = graphic.height as u16;

    let graphic_id = next_graphic_id();

    let scrolling = placement.scroll;

    let leftmost = if scrolling { term.grid().cursor.point.column.0 } else { 0 };

    // A very simple optimization is to detect if a new graphic is completely
    // replacing a previous one. This happens if the following conditions are
    // met:
    //
    // - Both graphics are attached to the same top-left cell.
    // - Both graphics have the same size.
    // - The new graphic does not contain transparent pixels.
    //
    // In this case, we will ignore cells with a reference to the replaced
    // graphic.

    let skip_textures = {
        if graphic.maybe_transparent() {
            HashSet::new()
        } else {
            let mut set = HashSet::new();

            let line = if scrolling { term.grid().cursor.point.line } else { Line(0) };

            if let Some(old_graphics) = term.grid()[line][Column(leftmost)].graphics() {
                for graphic in old_graphics {
                    let tex = &*graphic.texture;
                    if tex.width == width
                        && tex.height == height
                        && tex.cell_width == cell_width
                        && tex.cell_height == cell_height
                    {
                        set.insert(tex.id);
                    }
                }
            }

            set
        }
    };

    // Fill the cells under the graphic.
    //
    // The cell in the first column contains a reference to the graphic, with
    // the offset from the start. The rest of the cells are not overwritten,
    // allowing any text behind transparent portions of the image to be
    // visible.

    let texture = Arc::new(TextureRef {
        id: graphic_id,
        width,
        height,
        cell_width,
        cell_height,
        texture_operations: Arc::downgrade(&term.graphics.texture_operations),
    });

    for (top, offset_y) in (0..).zip((0..height).step_by(cell_height)) {
        let line = if scrolling {
            term.grid().cursor.point.line
        } else {
            // Check if the image is beyond the screen limit.
            if top >= term.screen_lines() as i32 {
                break;
            }

            Line(top)
        };

        // Store a reference to the graphic in the first column.
        let row_len = term.grid()[line].len();
        for (left, offset_x) in (leftmost..).zip((0..width).step_by(cell_width)) {
            if left >= row_len {
                break;
            }

            let texture_operations = Arc::downgrade(&term.graphics.texture_operations);
            let graphic_cell =
                GraphicCell { texture: texture.clone(), offset_x, offset_y, texture_operations };

            let mut cell = term.grid().cursor.template.clone();
            let cell_ref = &mut term.grid_mut()[line][Column(left)];

            // If the cell contains any graphics, and the region of the cell
            // is not fully filled by the new graphic, the old graphics are
            // kept in the cell.
            let graphics = match cell_ref.take_graphics() {
                Some(mut old_graphics)
                    if old_graphics
                        .iter()
                        .any(|graphic| !skip_textures.contains(&graphic.texture.id))
                        && !graphic.is_filled(
                            offset_x as usize,
                            offset_y as usize,
                            cell_width,
                            cell_height,
                        ) =>
                {
                    // Ensure that we don't exceed the graphics limit per cell.
                    while old_graphics.len() >= MAX_GRAPHICS_PER_CELL {
                        drop(old_graphics.remove(0));
                    }

                    old_graphics.push(graphic_cell);
                    old_graphics
                },

                _ => smallvec::smallvec![graphic_cell],
            };

            cell.set_graphics(graphics);
            *cell_ref = cell;
        }

        term.mark_line_damaged(line);

        // Linefeed between rows only: the final linefeed, when required, is
        // performed by the cursor placement below.
        if scrolling && offset_y < height.saturating_sub(cell_height as u16) {
            term.linefeed();
        }
    }

    match placement.cursor {
        // Without scrolling the cursor keeps its original position.
        CursorMove::NextLine if scrolling => {
            term.linefeed();
            term.carriage_return();
        },
        CursorMove::Right(columns) => term.move_forward(columns),
        _ => (),
    }

    // Add the graphic data to the pending queue, stamped with the cell metrics
    // used to tile it.
    term.graphics.push_pending(GraphicData {
        id: graphic_id,
        cell_width: cell_width as u16,
        cell_height: cell_height as u16,
        ..graphic
    });
}

#[test]
fn check_opaque_region() {
    let graphic = GraphicData {
        id: GraphicId(0),
        width: 10,
        height: 10,
        color_type: ColorType::Rgb,
        pixels: vec![255; 10 * 10 * 3],
        is_opaque: true,
        cell_width: 0,
        cell_height: 0,
    };

    assert!(graphic.is_filled(1, 1, 3, 3));
    assert!(!graphic.is_filled(8, 8, 10, 10));

    let pixels = {
        // Put a transparent 3x3 box inside the picture.
        let mut data = vec![255; 10 * 10 * 4];
        for y in 3..6 {
            let offset = y * 10 * 4;
            data[offset..offset + 3 * 4].fill(0);
        }
        data
    };

    let graphic = GraphicData {
        id: GraphicId(0),
        pixels,
        width: 10,
        height: 10,
        color_type: ColorType::Rgba,
        is_opaque: false,
        cell_width: 0,
        cell_height: 0,
    };

    assert!(graphic.is_filled(0, 0, 3, 3));
    assert!(!graphic.is_filled(1, 1, 4, 4));
}
