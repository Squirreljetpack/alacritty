//! End-to-end coverage for Sixel drawing.
//!
//! The decoder is covered pixel-exactly in `alacritty_terminal`; this test
//! starts from encoded Sixel bytes and covers everything after the grid:
//! texture upload, the graphics shader, and the pixels that end up in the
//! framebuffer. It renders into an offscreen framebuffer on a surfaceless GL
//! context, so it needs no window system.

use std::ptr;

use alacritty_terminal::event::{Event, EventListener};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config as TermConfig, Term, point_to_viewport};
use alacritty_terminal::vte::ansi::Processor;
use glutin::config::{ConfigSurfaceTypes, ConfigTemplateBuilder};
use glutin::context::{NotCurrentContext, PossiblyCurrentContext};
use glutin::display::{Display, DisplayApiPreference};
use glutin::prelude::*;
use smallvec::SmallVec;

use crate::config::AlacrittyConfig;
use crate::display::SizeInfo;
use crate::display::color::Rgb;
use crate::display::content::{RenderableCell, RenderableCellExtra, RenderableGraphicCell};
use crate::gl;
use crate::renderer::Renderer;
use crate::renderer::graphics::RenderList;
use crate::renderer::platform::create_gl_context;

/// 20×12 pixels of solid red in color register 1, covering two cells of the
/// first row at the cell metrics used by the harness.
const RED_SIXEL: &[u8] = b"\x1bPq#1;2;100;0;0!20~-!20~\x1b\\";

/// libsixel output for the 64×64 Alacritty icon, with the RGBA pixels the
/// decoder produces for it.
const ICON_SIXEL: &[u8] =
    include_bytes!("../../alacritty_terminal/tests/sixel/testimage_libsixel.sixel");
const ICON_RGBA: &[u8] =
    include_bytes!("../../alacritty_terminal/tests/sixel/testimage_libsixel.rgba");

/// Terminal viewport used by the harness, in pixels, with 10×20 cells.
const VIEW_WIDTH: f32 = 320.;
const VIEW_HEIGHT: f32 = 240.;
const CELL_WIDTH: f32 = 10.;
const CELL_HEIGHT: f32 = 20.;

/// A rendered frame, with rows in screen order (first row on top).
struct Frame {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

impl Frame {
    /// Color of the pixel at the given screen position.
    fn pixel(&self, x: usize, y: usize) -> [u8; 4] {
        // GL framebuffers are addressed bottom-up.
        let offset = ((self.height - 1 - y) * self.width + x) * 4;
        self.pixels[offset..offset + 4].try_into().unwrap()
    }
}

#[test]
fn solid_red_sixel_is_drawn() {
    let frame = render(RED_SIXEL);

    // The graphic covers the two cells of the first row that it spans.
    let red = [255, 0, 0, 255];
    for y in 0..12 {
        for x in 0..20 {
            assert_eq!(frame.pixel(x, y), red, "pixel ({x}, {y})");
        }
    }

    // The graphic is not scaled beyond the pixels it covers.
    assert_ne!(frame.pixel(20, 6), red);
    assert_ne!(frame.pixel(10, 12), red);

    // The rest of the frame keeps the background color.
    let background = frame.pixel(100, 100);
    assert_ne!(background, red);
    assert_eq!(frame.pixel(160, 120), background);
}

#[test]
fn sixel_texture_is_drawn_pixel_exact() {
    let frame = render(ICON_SIXEL);
    let size = 64;

    let mut mismatches = 0;
    let mut first_mismatch: Option<(usize, usize, [u8; 4], [u8; 4])> = None;
    for y in 0..size {
        for x in 0..size {
            let expected = &ICON_RGBA[(y * size + x) * 4..][..4];
            let actual = frame.pixel(x, y);
            if actual != expected {
                mismatches += 1;
                first_mismatch.get_or_insert((x, y, actual, expected.try_into().unwrap()));
            }
        }
    }

    assert_eq!(
        mismatches, 0,
        "first mismatch at {:?} (x, y, actual, expected) of {size}×{size} pixels",
        first_mismatch
    );
    // The graphic is fully opaque, so it also has to cover the background.
    assert!(frame.pixel(size, size) != frame.pixel(0, 0));
}

/// Render the given Sixel payload and read the frame back from the GPU.
fn render(sixel: &[u8]) -> Frame {
    let (display, context) = headless_context();
    let size_info = SizeInfo::new(VIEW_WIDTH, VIEW_HEIGHT, CELL_WIDTH, CELL_HEIGHT, 0., 0., false);

    // Feed the payload through the parser a pty read loop would use.
    let mut term = Term::new(TermConfig::default(), &size_info, Mock);
    let mut processor: Processor = Processor::new();
    processor.advance(&mut term, sixel);
    let queues = term.graphics_take_queues().expect("no graphic was decoded");

    let mut renderer = Renderer::new(&context, None).expect("failed to build the renderer");
    renderer.resize(&size_info);

    let (width, height) = (size_info.width() as i32, size_info.height() as i32);
    create_framebuffer(width, height);

    // The text renderer normally enables blending before the graphics pass.
    unsafe {
        gl::Enable(gl::BLEND);
        gl::BlendFunc(gl::SRC1_COLOR, gl::ONE_MINUS_SRC1_COLOR);
    }

    // Draw the graphic the way the display does: clear, upload, then draw.
    renderer.clear(&size_info, &AlacrittyConfig::default().bg_config(1.));
    renderer.graphics_run_updates(queues);
    renderer.graphics_draw(render_list(&term), &size_info);
    renderer.finish();

    let pixels = read_pixels(width, height);
    drop(context);
    drop(display);

    Frame { width: width as usize, height: height as usize, pixels }
}

/// Collect the graphics of the visible cells, like the display's cell
/// iterator does.
fn render_list(term: &Term<Mock>) -> RenderList {
    let display_offset = term.grid().display_offset();
    let mut list = RenderList::default();

    for cell in term.grid().display_iter() {
        let Some(graphics) = cell.graphics() else { continue };
        let Some(point) = point_to_viewport(display_offset, cell.point) else { continue };

        let graphics: SmallVec<[RenderableGraphicCell; 1]> = graphics
            .iter()
            .map(|graphic| RenderableGraphicCell {
                id: graphic.texture.id,
                offset_x: graphic.offset_x,
                offset_y: graphic.offset_y,
            })
            .collect();

        // Only the graphic reference of the cell matters here, the rest of
        // the cell is left at its defaults.

        list.update(&RenderableCell {
            character: ' ',
            point,
            fg: Rgb::default(),
            bg: Rgb::default(),
            bg_alpha: 0.,
            underline: Rgb::default(),
            flags: Flags::empty(),
            extra: Some(Box::new(RenderableCellExtra {
                zerowidth: None,
                hyperlink: None,
                graphics: Some(graphics),
            })),
        });
    }

    list
}

/// Bind an offscreen RGBA8 target for the renderer to draw into.
fn create_framebuffer(width: i32, height: i32) {
    let (mut framebuffer, mut texture) = (0, 0);

    unsafe {
        gl::GenFramebuffers(1, &mut framebuffer);
        gl::BindFramebuffer(gl::FRAMEBUFFER, framebuffer);

        gl::GenTextures(1, &mut texture);
        gl::BindTexture(gl::TEXTURE_2D, texture);
        gl::TexImage2D(
            gl::TEXTURE_2D,
            0,
            gl::RGBA8 as gl::types::GLint,
            width,
            height,
            0,
            gl::RGBA,
            gl::UNSIGNED_BYTE,
            ptr::null(),
        );
        gl::FramebufferTexture2D(
            gl::FRAMEBUFFER,
            gl::COLOR_ATTACHMENT0,
            gl::TEXTURE_2D,
            texture,
            0,
        );

        let status = gl::CheckFramebufferStatus(gl::FRAMEBUFFER);
        assert_eq!(status, gl::FRAMEBUFFER_COMPLETE, "incomplete framebuffer");
    }
}

/// Read the whole framebuffer, bottom row first.
fn read_pixels(width: i32, height: i32) -> Vec<u8> {
    let mut pixels = vec![0; (width * height * 4) as usize];

    unsafe {
        gl::PixelStorei(gl::PACK_ALIGNMENT, 1);
        gl::ReadPixels(
            0,
            0,
            width,
            height,
            gl::RGBA,
            gl::UNSIGNED_BYTE,
            pixels.as_mut_ptr().cast(),
        );
    }

    pixels
}

/// Create a GL context that renders without a window system.
fn headless_context() -> (Display, PossiblyCurrentContext) {
    let display = platform_display();

    let template = ConfigTemplateBuilder::new().with_surface_type(ConfigSurfaceTypes::PBUFFER);
    let config = unsafe { display.find_configs(template.build()) }
        .expect("failed to query GL configs")
        .reduce(|a, b| if a.num_samples() > b.num_samples() { a } else { b })
        .expect("no GL config available");

    let not_current =
        create_gl_context(&display, &config, None).expect("failed to create the GL context");

    let context = match not_current {
        NotCurrentContext::Egl(context) => {
            context.make_current_surfaceless().map(PossiblyCurrentContext::Egl)
        },
        #[cfg(target_os = "macos")]
        NotCurrentContext::Cgl(context) => {
            context.make_current_surfaceless().map(PossiblyCurrentContext::Cgl)
        },
        _ => unimplemented!("unsupported GL context backend"),
    }
    .expect("failed to make the GL context current");

    (display, context)
}

/// Display handle for the platform's GL implementation.
#[cfg(target_os = "macos")]
fn platform_display() -> Display {
    unsafe {
        Display::new(
            winit::raw_window_handle::RawDisplayHandle::AppKit(
                winit::raw_window_handle::AppKitDisplayHandle::new(),
            ),
            DisplayApiPreference::Cgl,
        )
    }
    .expect("failed to connect to the CGL display")
}

/// Display handle for the platform's GL implementation.
///
/// The EGL device platform renders without a window system; the X11 platform
/// is used as a fallback when the machine exposes no DRM device.
#[cfg(all(unix, not(target_os = "macos")))]
fn platform_display() -> Display {
    let device = glutin::api::egl::device::Device::query_devices().ok().and_then(|devices| {
        devices.into_iter().find(|device| device.extensions().contains("EGL_EXT_device_drm"))
    });

    if let Some(device) = device {
        let display = unsafe { glutin::api::egl::display::Display::with_device(&device, None) };
        return Display::Egl(display.expect("failed to create the EGL device display"));
    }

    unsafe {
        Display::new(
            winit::raw_window_handle::RawDisplayHandle::Xlib(
                winit::raw_window_handle::XlibDisplayHandle::new(None, 0),
            ),
            DisplayApiPreference::Egl,
        )
    }
    .expect("failed to connect to the EGL display")
}

/// Listener for the events the terminal can send; the harness reacts to none.
struct Mock;

impl EventListener for Mock {
    fn send_event(&self, _event: Event) {}
}
