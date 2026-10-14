//! Sixel integration tests: DCS payload → parser → grid references → queues.

use std::sync::{Arc, Mutex};

use alacritty_terminal::event::{Event, EventListener, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::Processor;

/// A 20×12 solid red Sixel (two cells wide, one cell tall at 10×20 cells).
const SIXEL: &[u8] = b"\x1bPq#1;2;100;0;0!20~-!20~\x1b\\";

#[derive(Copy, Clone)]
struct TestSize {
    columns: usize,
    screen_lines: usize,
}

impl TestSize {
    fn new() -> Self {
        Self { columns: 80, screen_lines: 24 }
    }
}

impl Dimensions for TestSize {
    fn total_lines(&self) -> usize {
        self.screen_lines
    }

    fn screen_lines(&self) -> usize {
        self.screen_lines
    }

    fn columns(&self) -> usize {
        self.columns
    }

    fn cell_width(&self) -> f32 {
        10.0
    }

    fn cell_height(&self) -> f32 {
        20.0
    }
}

#[derive(Copy, Clone)]
struct Mock;

impl EventListener for Mock {
    fn send_event(&self, _event: Event) {}
}

/// Listener that records the events sent by the terminal, and answers text
/// area size requests with a fixed window size like the display would.
#[derive(Clone)]
struct Capture {
    events: Arc<Mutex<Vec<Event>>>,
    size: WindowSize,
}

impl Capture {
    fn new() -> Self {
        let size = WindowSize { num_lines: 24, num_cols: 80, cell_width: 10, cell_height: 20 };
        Self { events: Arc::default(), size }
    }

    /// Text written back to the application.
    fn writes(&self) -> Vec<String> {
        self.events
            .lock()
            .unwrap()
            .iter()
            .filter_map(|event| match event {
                Event::PtyWrite(text) => Some(text.clone()),
                _ => None,
            })
            .collect()
    }
}

impl EventListener for Capture {
    fn send_event(&self, event: Event) {
        let event = match event {
            Event::TextAreaSizeRequest(format) => Event::PtyWrite(format(self.size)),
            event => event,
        };

        self.events.lock().unwrap().push(event);
    }
}

fn term() -> Term<Mock> {
    Term::new(Config::default(), &TestSize::new(), Mock)
}

fn advance<T: EventListener>(term: &mut Term<T>, bytes: &[u8]) {
    let mut processor: Processor = Processor::new();
    processor.advance(term, bytes);
}

#[test]
fn sixel_fills_cells_and_scrolls_cursor() {
    let mut term = term();
    advance(&mut term, SIXEL);

    // The graphic covers one reference per covered cell, with the pixel
    // offset of the cell inside the image.
    let first = term.grid()[Line(0)][Column(0)].graphics().unwrap();
    let second = term.grid()[Line(0)][Column(1)].graphics().unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(second.len(), 1);
    assert_eq!((first[0].offset_x, first[0].offset_y), (0, 0));
    assert_eq!((second[0].offset_x, second[0].offset_y), (10, 0));

    // Without mode 80 the cursor moves below the graphic.
    let cursor = term.grid().cursor.point;
    assert_eq!(cursor.line, Line(1));
    assert_eq!(cursor.column, Column(0));

    // The decoded graphic is queued for upload, stamped with the cell metrics
    // used to tile it.
    let queues = term.graphics_take_queues().unwrap();
    assert_eq!(queues.pending.len(), 1);
    assert!(queues.remove_queue.is_empty());
    assert!(queues.clear_subregions.is_empty());

    let graphic = &queues.pending[0];
    assert_eq!((graphic.width, graphic.height), (20, 12));
    assert_eq!((graphic.cell_width, graphic.cell_height), (10, 20));
    assert_eq!(graphic.pixels.len(), 20 * 12 * 4);
}

#[test]
fn sixel_mode_80_is_anchored_and_keeps_cursor() {
    let mut term = term();
    advance(&mut term, b"\x1b[?80h\x1b[3;5H");
    let cursor = term.grid().cursor.point;
    assert_eq!((cursor.line, cursor.column), (Line(2), Column(4)));

    advance(&mut term, SIXEL);

    // Anchored at the top-left corner instead of at the cursor.
    assert!(term.grid()[Line(0)][Column(0)].graphics().is_some());
    assert!(term.grid()[Line(2)][Column(4)].graphics().is_none());

    // The cursor is left untouched.
    assert_eq!(term.grid().cursor.point, cursor);
}

#[test]
fn text_over_sixel_queues_clear_subregion() {
    let mut term = term();
    advance(&mut term, SIXEL);

    // Overwrite the first cell of the graphic with text.
    advance(&mut term, b"\x1b[1;1HX");

    let queues = term.graphics_take_queues().unwrap();
    assert_eq!(queues.pending.len(), 1);
    assert!(queues.remove_queue.is_empty());
    assert_eq!(queues.clear_subregions.len(), 1);

    let cleared = &queues.clear_subregions[0];
    assert_eq!((cleared.x, cleared.y), (0, 0));
}

#[test]
fn sixel_overwritten_before_draw_is_dropped() {
    let mut term = term();
    advance(&mut term, SIXEL);

    // Replace both cells before the renderer sees the graphic, so its texture
    // is removed and the graphic must not be uploaded or cleared.
    advance(&mut term, b"\x1b[1;1HXY");

    let queues = term.graphics_take_queues().unwrap();
    assert!(queues.pending.is_empty());
    assert_eq!(queues.remove_queue.len(), 1);
    assert!(queues.clear_subregions.is_empty());
}

#[test]
fn xtsmgraphics_color_registers() {
    let listener = Capture::new();
    let mut term = Term::new(Config::default(), &TestSize::new(), listener.clone());

    // Read current, read maximum, set, read back, reset, read back.
    advance(&mut term, b"\x1b[?1;1S\x1b[?1;4S\x1b[?1;3;256S\x1b[?1;1S\x1b[?1;2S\x1b[?1;1S");

    assert_eq!(
        listener.writes(),
        [
            "\x1b[?1;0;1024S",
            "\x1b[?1;0;1024S",
            "\x1b[?1;0;256S",
            "\x1b[?1;0;256S",
            "\x1b[?1;0;1024S",
            "\x1b[?1;0;1024S",
        ]
    );
}

#[test]
fn xtsmgraphics_geometry() {
    let listener = Capture::new();
    let mut term = Term::new(Config::default(), &TestSize::new(), listener.clone());

    // Read maximum, set, read current (text area clamped by the maximum), reset,
    // read maximum again.
    advance(&mut term, b"\x1b[?2;4S\x1b[?2;3;100;50S\x1b[?2;1S\x1b[?2;2S\x1b[?2;4S");

    assert_eq!(
        listener.writes(),
        [
            "\x1b[?2;0;4096;4096S",
            "\x1b[?2;0;100;50S",
            "\x1b[?2;0;100;50S",
            "\x1b[?2;0;800;480S",
            "\x1b[?2;0;4096;4096S",
        ]
    );
}

#[test]
fn xtsmgraphics_invalid_items() {
    let listener = Capture::new();
    let mut term = Term::new(Config::default(), &TestSize::new(), listener.clone());

    // ReGIS geometry, an unknown operation and an unknown item.
    advance(&mut term, b"\x1b[?3;1S\x1b[?1;9S\x1b[?9;1S");

    assert_eq!(listener.writes(), ["\x1b[?3;1S", "\x1b[?1;2S", "\x1b[?9;1S"]);
}

#[test]
fn color_register_limit_is_enforced() {
    let listener = Capture::new();
    let mut term = Term::new(Config::default(), &TestSize::new(), listener.clone());

    // Lower the limit below the register used by the graphic.
    advance(&mut term, b"\x1b[?1;3;2S");
    advance(&mut term, b"\x1bPq#3;2;100;100;100~\x1b\\");

    // Register 3 is beyond the limit, so the pixels keep the fallback color.
    let queues = term.graphics_take_queues().unwrap();
    assert_eq!(&queues.pending[0].pixels[..4], [0, 0, 0, 255]);
}

#[test]
fn grid_resize_keeps_graphics_without_clear_operations() {
    let mut term = term();
    advance(&mut term, SIXEL);
    let _ = term.graphics_take_queues();

    // Growing the grid copies rows, sharing and then dropping cell extras.
    // That must not drop graphic references nor queue clear operations.
    term.resize(TestSize { columns: 100, ..TestSize::new() });

    assert!(term.grid()[Line(0)][Column(0)].graphics().is_some());
    assert!(term.grid()[Line(0)][Column(1)].graphics().is_some());
    assert!(term.graphics_take_queues().is_none());
}
