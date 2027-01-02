// Native CPU adapter for actual upstream Rust ReplayPainter dispatch.
// First trusted fixture only. Unsupported operations poison the staged frame.
use core::ffi::c_void;
use libcompositing_rust::{
    display_list::{
        IntoBytes,
        builder::{
            DisplayListBuilder, PendingInlineClip, RecordedDisplayList, for_each_command,
            inline_clips_of, inline_transform_of, read_command,
        },
        commands::{
            Blend, ClipMode, ContextRef, DisplayListCommandType, DrawEllipse, EffectNodeIndex,
            FillRect, InlineClipKind, ReplayClip, ReplayLayer, DrawGlyphRun, DisplayListGlyph, FontResourceId, FontSmoothing,
        },
        raster_caches::RasterCaches,
        replay::{
            ImageSource, Paint, PaintRaster, PaintSource, RecordsContext, ReplayCanvas,
            ReplayFrame, ReplayPainter, Shape, UseImage, replay_records,
        },
        validate::validate_tape,
    },
    host::{CanvasAtStart, GlyphRunDraw, ImageDraw, RasterDraw, Stroke, SurfaceDraw},
    visual_context::VisualContextTree,
};
use libgfx_rust::{
    AffineTransform, Color, CompositingAndBlendingOperator, FloatMatrix4x4, FloatRect,
    FloatVector3, FloatPoint, GlyphRunOrientation, IntRect, IntSize, WindingRule, font::FontHandle, image_frame::ImageFrameHandle, path::Path,
};
unsafe extern "C" {
    fn r9_font_draw_replay_run(
        ctx: *mut c_void,
        bytes: *const u8,
        len: usize,
        glyphs: *const DisplayListGlyph,
        count: usize,
        pixel_size: f32,
        x: f32,
        baseline: f32,
        ascent: f32,
        color: u32,
    ) -> bool;
    fn r9_cpu_canvas_new(
        pixels: *mut u32,
        count: usize,
        width: i32,
        height: i32,
        stride: usize,
    ) -> *mut c_void;
    fn r9_cpu_canvas_drop(ctx: *mut c_void);
    fn r9_cpu_canvas_finish(ctx: *mut c_void) -> bool;
    fn r9_cpu_canvas_init(ctx: *mut c_void) -> bool;
    fn r9_cpu_canvas_matrix(ctx: *mut c_void, matrix: *const f32) -> bool;
    fn r9_cpu_canvas_save(ctx: *mut c_void) -> bool;
    fn r9_cpu_canvas_restore(ctx: *mut c_void) -> bool;
    fn r9_cpu_canvas_clip(
        ctx: *mut c_void,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        difference: bool,
        aa: bool,
    ) -> bool;
    fn r9_cpu_canvas_concat(ctx: *mut c_void, matrix: *const f32) -> bool;
    fn r9_cpu_canvas_fill(
        ctx: *mut c_void,
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        argb: u32,
        aa: bool,
    ) -> bool;
}
struct CpuPainter<'a> {
    fonts: &'a [(FontResourceId, &'a FontHandle)],
    ctx: *mut c_void,
    failed: bool,
    depth: usize,
}
impl CpuPainter<'_> {
    fn mark(&mut self, ok: bool) {
        self.failed |= !ok;
    }
    fn reject(&mut self) {
        self.failed = true;
    }
}
impl Drop for CpuPainter<'_> {
    fn drop(&mut self) {
        unsafe { r9_cpu_canvas_drop(self.ctx) }
    }
}
impl ReplayPainter for CpuPainter<'_> {
    type Raster = ();
    type Image = ();
    fn set_matrix(&mut self, m: &FloatMatrix4x4) {
        if !m.elements.iter().flatten().all(|x| x.is_finite()) {
            self.reject();
            return;
        }
        self.mark(unsafe { r9_cpu_canvas_matrix(self.ctx, m.elements.as_ptr().cast()) });
    }
    fn push_clip(&mut self, c: &ReplayClip) {
        self.push();
        if c.corner_radii.has_any_radius() {
            self.reject();
            return;
        }
        let r = c.rect;
        self.mark(unsafe {
            r9_cpu_canvas_clip(
                self.ctx,
                r.x,
                r.y,
                r.width,
                r.height,
                c.mode == ClipMode::Difference,
                c.anti_aliased,
            )
        });
    }
    fn push_clip_path(&mut self, _: &Path, _: WindingRule) {
        self.push();
        self.reject();
    }
    fn push_layer(&mut self, _: &ReplayLayer) {
        self.push();
        self.reject();
    }
    fn pop(&mut self) {
        if self.depth == 0 {
            self.reject();
            return;
        }
        self.mark(unsafe { r9_cpu_canvas_restore(self.ctx) });
        self.depth -= 1;
    }
    fn push_device_space_plane_clip(&mut self, _: &[FloatVector3]) {
        self.push();
        self.reject();
    }
    fn push_transform(&mut self, t: &AffineTransform) {
        self.push();
        self.mark(unsafe { r9_cpu_canvas_concat(self.ctx, t.values.as_ptr()) });
    }
    fn push(&mut self) {
        let ok = unsafe { r9_cpu_canvas_save(self.ctx) };
        self.mark(ok);
        if ok {
            self.depth += 1;
        }
    }
    fn clip_path_bytes(&mut self, _: &[u8], _: WindingRule, _: ClipMode) {
        self.reject();
    }
    fn draw_glyph_run(&mut self, draw: &GlyphRunDraw<'_>, paint: &Paint<'_, ()>) {
        let Some((_, font)) = self.fonts.iter().find(|(id, _)| *id == draw.font_id) else {
            self.reject();
            return;
        };
        let PaintSource::Color(color) = paint.source else {
            self.reject();
            return;
        };
        if draw.scale != 1.0
            || draw.horizontal_scale != 1.0
            || draw.stroke_width != 0.0
            || draw.lcd_antialiased
            || paint.blend != Blend::NORMAL
            || paint.opacity != 1.0
            || paint.blur_sigma != 0.0
            || !paint.filter_bytes.is_empty()
            || paint.color_glyphs_as_silhouettes
            || self.failed
        {
            self.reject();
            return;
        }
        let bytes = font.typeface().facts().font_data.as_slice();
        let glyphs = draw.glyphs.as_slice();
        if glyphs.iter().any(|g| {
            !g.position.x.is_finite()
                || !g.position.y.is_finite()
                || g.position.x.abs() > 4096.0
                || g.position.y.abs() > 4096.0
                || g.glyph_id > u16::MAX as u32
        }) {
            self.reject();
            return;
        }
        let argb = u32::from_be_bytes([color.alpha(), color.red(), color.green(), color.blue()]);
        // SAFETY: synchronous call borrows the local retained face, glyph
        // span validated on admission, and this exclusive live SkCanvas.
        self.mark(unsafe {
            r9_font_draw_replay_run(
                self.ctx,
                bytes.as_ptr(),
                bytes.len(),
                glyphs.as_ptr(),
                glyphs.len(),
                font.facts().pixel_size,
                draw.baseline_start.x,
                draw.baseline_start.y,
                font.facts().metrics.ascent,
                argb,
            )
        });
    }
    fn bounds_of_glyph_run(&mut self, _: &GlyphRunDraw<'_>) -> FloatRect {
        self.reject();
        FloatRect::default()
    }
    fn with_image(&mut self, _: &ImageSource, _: UseImage<'_, Self>) {
        self.reject();
    }
    fn draw_image(&mut self, _: &(), _: &ImageDraw<'_>) {
        self.reject();
    }
    fn paints_on_gpu(&self) -> bool {
        false
    }
    fn make_raster(
        &mut self,
        _: IntSize,
        _: CanvasAtStart,
        _: PaintRaster<'_, Self>,
    ) -> Option<()> {
        self.reject();
        None
    }
    fn draw_raster(&mut self, _: &(), _: &RasterDraw) {
        self.reject();
    }
    fn paint_image_frame(
        &mut self,
        _: IntSize,
        _: CanvasAtStart,
        _: PaintRaster<'_, Self>,
    ) -> Option<ImageFrameHandle> {
        self.reject();
        None
    }
    fn fill(&mut self, shape: &Shape<'_>, paint: &Paint<'_, ()>) {
        if self.failed {
            return;
        }
        let (Shape::Rect(rect), PaintSource::Color(color)) = (shape, paint.source) else {
            self.reject();
            return;
        };
        if paint.blend != Blend::NORMAL
            || paint.opacity != 1.0
            || paint.blur_sigma != 0.0
            || paint.blur_ignores_matrix
            || paint.color_glyphs_as_silhouettes
            || !paint.filter_bytes.is_empty()
        {
            self.reject();
            return;
        }
        let argb = u32::from_be_bytes([color.alpha(), color.red(), color.green(), color.blue()]);
        self.mark(unsafe {
            r9_cpu_canvas_fill(
                self.ctx,
                rect.x,
                rect.y,
                rect.width,
                rect.height,
                argb,
                paint.anti_aliased,
            )
        });
    }
    fn stroke(&mut self, _: &Shape<'_>, _: &Stroke<'_>, _: &Paint<'_, ()>) {
        self.reject();
    }
    fn draw_surface(&mut self, _: &SurfaceDraw) {
        self.reject();
    }
}
fn bounded_rect(r: FloatRect) -> bool {
    [r.x, r.y, r.width, r.height].into_iter().all(|v| v.is_finite() && v.abs() <= 4096.0)
        && r.width >= 0.0
        && r.height >= 0.0
}

// This is admission policy for the fixture's narrow palette of actual
// replay operations, not a second tape interpreter. No raw client intake.
fn admit_rect_tape(tape: &RecordedDisplayList) -> bool {
    admit_tape(tape, None)
}
fn admit_tape(tape: &RecordedDisplayList, font: Option<FontResourceId>) -> bool {
    admit_tape_resources(tape, font.as_slice())
}
fn admit_tape_resources(tape: &RecordedDisplayList, fonts: &[FontResourceId]) -> bool {
    // A bounded resource closure; duplicate and missing references must fail.
    if fonts.len() > 2 || (fonts.len() == 2 && fonts[0] == fonts[1]) {
        return false;
    }
    let Ok(runs) = validate_tape(&tape.bytes, tape.command_runs.as_slice().as_bytes()) else {
        return false;
    };
    if runs.iter().any(|run| run.context != ContextRef::default()) {
        return false;
    }
    let mut accepted = true;
    let mut commands = 0u32;
    let mut used = [false; 2];
    for_each_command(&tape.bytes, |header, _, payload| {
        commands += 1;
        if header.command_type == DisplayListCommandType::DrawGlyphRun {
            let command = read_command::<DrawGlyphRun>(payload);
            let id = command.font_id;
            let span = command.glyphs;
            let orientation = command.orientation;
            let Some(index) = fonts.iter().position(|candidate| *candidate == id) else {
                accepted = false;
                return;
            };
            used[index] = true;
            if header.inline_clip_count != 0
                || inline_transform_of(header, payload).is_some()
                || orientation != GlyphRunOrientation::Horizontal
                || command.font_smoothing != FontSmoothing::Auto
                || command.scale != 1.0
                || command.horizontal_scale != 1.0
                || command.stroke_width != 0.0
                || span.size == 0
                || span.size as usize > 64 * size_of::<DisplayListGlyph>()
                || !bounded_rect(command.rect.to_float())
                || !bounded_rect(command.glyph_bounding_rect.to_float())
            {
                accepted = false;
            }
            return;
        }
        if header.command_type != DisplayListCommandType::FillRect || header.inline_clip_count > 4 {
            accepted = false;
            return;
        }
        let command = read_command::<FillRect>(payload);
        let blend = command.compositing_and_blending_operator;
        if blend != CompositingAndBlendingOperator::Normal
            || !command.background_color_animation_effect.is_none()
            || !bounded_rect(command.rect.to_float())
        {
            accepted = false;
        }
        for clip in inline_clips_of(header, payload) {
            if clip.kind != InlineClipKind::Rect
                || clip.corner_radii.has_any_radius()
                || !bounded_rect(clip.clip_rect_or_path_device_bounds)
            {
                accepted = false;
            }
        }
        if let Some(t) = inline_transform_of(header, payload)
            && !t.values.iter().all(|v| v.is_finite() && v.abs() <= 4096.0)
        {
            accepted = false;
        }
    });
    accepted && (1..=64).contains(&commands) && used[..fonts.len()].iter().all(|&used| used)
}

unsafe fn render_rect_tape(tape: &RecordedDisplayList, pixels: *mut u32, count: usize) -> bool {
    unsafe { render_tape(tape, pixels, count, None) }
}
unsafe fn render_tape(
    tape: &RecordedDisplayList,
    pixels: *mut u32,
    count: usize,
    font: Option<&FontHandle>,
) -> bool {
    // Preserve the original fixture ABI; all dimensions are now explicit
    // at the internal replay boundary.
    unsafe { render_tape_in(tape, pixels, count, font, SurfaceSize::FIXTURE) }
}

#[derive(Clone, Copy)]
struct SurfaceSize {
    width: i32,
    height: i32,
    stride: usize,
}

impl SurfaceSize {
    const FIXTURE: Self = Self {
        width: 127,
        height: 61,
        stride: 131,
    };

    fn valid(self, count: usize) -> bool {
        (1..=4096).contains(&self.width)
            && (1..=4096).contains(&self.height)
            && self.stride >= self.width as usize
            && self.stride.checked_mul(self.height as usize) == Some(count)
            && count <= 64 * 1024 * 1024 / size_of::<u32>()
    }
}

unsafe fn render_tape_in(
    tape: &RecordedDisplayList,
    pixels: *mut u32,
    count: usize,
    font: Option<&FontHandle>,
    size: SurfaceSize,
) -> bool {
    // SAFETY: forwarded exclusive surface and local retained face.
    unsafe {
        render_tape_bound(
            tape,
            pixels,
            count,
            font.map(|f| (FontResourceId(f.id().0), f)),
            size,
        )
    }
}

unsafe fn render_tape_bound(
    tape: &RecordedDisplayList,
    pixels: *mut u32,
    count: usize,
    font: Option<(FontResourceId, &FontHandle)>,
    size: SurfaceSize,
) -> bool {
    // SAFETY: same exclusive surface and borrowed retained resource.
    unsafe { render_tape_resources(tape, pixels, count, font.as_slice(), size) }
}
unsafe fn render_tape_resources(
    tape: &RecordedDisplayList,
    pixels: *mut u32,
    count: usize,
    fonts: &[(FontResourceId, &FontHandle)],
    size: SurfaceSize,
) -> bool {
    if pixels.is_null()
        || !size.valid(count)
        || fonts.len() > 2
        || !admit_tape_resources(tape, &fonts.iter().map(|(id, _)| *id).collect::<Vec<_>>())
    {
        return false;
    }
    // SAFETY: caller lends an exclusive surface of the validated extent.
    let ctx = unsafe { r9_cpu_canvas_new(pixels, count, size.width, size.height, size.stride) };
    if ctx.is_null() {
        return false;
    }
    let mut painter = CpuPainter {
        ctx,
        failed: false,
        depth: 0,
        fonts,
    };
    painter.mark(unsafe { r9_cpu_canvas_init(ctx) });
    let rect = IntRect::new(0, 0, size.width, size.height);
    let start = CanvasAtStart {
        matrix: FloatMatrix4x4::identity(),
        clip_bounds: rect,
        shown_rect: rect,
        allows_lcd_text: false,
    };
    let tree = VisualContextTree::create_identity();
    let frame = ReplayFrame::unscrolled(0);
    let records = RecordsContext {
        tree: &tree,
        frame: &frame,
        scrollbar_part: None,
    };
    let mut rasters = RasterCaches::default();
    replay_records(
        &tape.bytes,
        &records,
        &mut ReplayCanvas::new(start, &mut painter, &mut rasters),
    );
    !painter.failed && painter.depth == 0 && unsafe { r9_cpu_canvas_finish(ctx) }
}

// The compositor's restricted real renderer returns exactly packed
// RGBA pixels. Only the validated rectangle or bounded two-font glyph profile
// is admitted here, not a general WebContent display list.
pub(crate) fn render_rect_frame(
    tape: &RecordedDisplayList,
    width: i32,
    height: i32,
) -> Option<Vec<u32>> {
    render_bound_frame(tape, width, height, None)
}

/// The wire identifier is scoped to a staged resource, never the local FontHandle ID.
pub(crate) fn render_bound_frame(
    tape: &RecordedDisplayList,
    width: i32,
    height: i32,
    font: Option<(FontResourceId, &FontHandle)>,
) -> Option<Vec<u32>> {
    render_resource_frame(tape, width, height, font.as_slice())
}
pub(crate) fn render_resource_frame(
    tape: &RecordedDisplayList,
    width: i32,
    height: i32,
    fonts: &[(FontResourceId, &FontHandle)],
) -> Option<Vec<u32>> {
    let size = SurfaceSize {
        width,
        height,
        stride: usize::try_from(width).ok()?,
    };
    let count = size.stride.checked_mul(usize::try_from(height).ok()?)?;
    if !size.valid(count)
        || fonts.len() > 2
        || !admit_tape_resources(tape, &fonts.iter().map(|(id, _)| *id).collect::<Vec<_>>())
    {
        return None;
    }
    let mut pixels = Vec::new();
    pixels.try_reserve_exact(count).ok()?;
    pixels.resize(count, 0);
    // SAFETY: exclusively owned full-stride backing and retained local fonts.
    unsafe { render_tape_resources(tape, pixels.as_mut_ptr(), count, fonts, size) }
        .then_some(pixels)
}

/// # Safety
/// If non-null and count is the accepted size, pixels names that many
/// writable, aligned u32 values and remains exclusive until return.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn r9_actual_replay_fixture(pixels: *mut u32, count: usize) -> bool {
    let rect = IntRect::new(0, 0, 127, 61);
    let mut builder = DisplayListBuilder::new();
    let fill = |rect, color| FillRect {
        rect,
        color,
        compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
        background_color_animation_effect: EffectNodeIndex::NONE,
    };
    builder.append(
        &fill(rect, Color::from_rgb(0, 0, 255)),
        &[],
        ContextRef::default(),
    );
    let clip = PendingInlineClip::intersecting_float_rect(FloatRect::new(7.0, 8.0, 79.0, 37.0));
    builder.append_with_inline_state(
        &fill(IntRect::new(0, 0, 100, 50), Color::from_rgb(255, 0, 0)),
        &[],
        ContextRef::default(),
        &[clip],
        Some(AffineTransform::new(1., 0., 0., 1., 7., 8.)),
    );
    builder.append(
        &fill(
            IntRect::new(53, 23, 61, 31),
            Color::from_rgba(0, 255, 0, 128),
        ),
        &[],
        ContextRef::default(),
    );
    let tape = builder.finish();
    // The same actual upstream display list must clip to a second target
    // without writing its row padding or either surrounding guard.
    let ok = unsafe { render_rect_tape(&tape, pixels, count) };
    ok && verify_dynamic_surface(&tape)
}

fn verify_dynamic_surface(tape: &RecordedDisplayList) -> bool {
    const GUARD: u32 = 0xcafebabe;
    const PAD: u32 = 0xdeadbeef;
    let size = SurfaceSize {
        width: 32,
        height: 24,
        stride: 37,
    };
    let count = size.stride * size.height as usize;
    let mut backing = vec![GUARD; count + 2];
    // Exercise rejection on both sides of the native boundary. In all
    // invalid cases the supplied backing must remain entirely unchanged.
    for (invalid, supplied) in [
        (SurfaceSize { width: 0, ..size }, count),
        (SurfaceSize { height: -1, ..size }, count),
        (
            SurfaceSize {
                width: 4097,
                ..size
            },
            count,
        ),
        (SurfaceSize { stride: 31, ..size }, count),
        (
            SurfaceSize {
                stride: usize::MAX,
                ..size
            },
            count,
        ),
        (
            SurfaceSize {
                stride: 64 * 1024 * 1024,
                ..size
            },
            count,
        ),
        (size, count - 1),
        (size, count + 1),
    ] {
        let ptr = backing[1..].as_mut_ptr();
        // SAFETY: invalid extents must be refused before accessing pixels.
        let rust_ok = unsafe { render_tape_in(tape, ptr, supplied, None, invalid) };
        let native = unsafe {
            r9_cpu_canvas_new(ptr, supplied, invalid.width, invalid.height, invalid.stride)
        };
        if !native.is_null() {
            unsafe { r9_cpu_canvas_drop(native) };
            return false;
        }
        if rust_ok || backing.iter().any(|&pixel| pixel != GUARD) {
            return false;
        }
    }
    let ptr = backing[1..=count].as_mut_ptr();
    // SAFETY: the middle count pixels are exclusive, between two guards.
    if !unsafe { render_tape_in(tape, ptr, count, None, size) } {
        return false;
    }
    if backing[0] != GUARD || backing[count + 1] != GUARD {
        return false;
    }
    for (y, row) in backing[1..=count].chunks_exact(size.stride).enumerate() {
        for (x, &pixel) in row.iter().enumerate() {
            let expected = match (x, y) {
                (32.., _) => PAD,
                (7.., 8..) => u32::from_le_bytes([255, 0, 0, 255]),
                _ => u32::from_le_bytes([0, 0, 255, 255]),
            };
            if pixel != expected {
                return false;
            }
        }
    }
    println!("r9 actual replay: bounded variable surface, clip and stride guards ok");
    true
}
/// # Safety
/// Same buffer ownership contract as r9_actual_replay_fixture.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn r9_actual_replay_reject_fixture(pixels: *mut u32, count: usize) -> bool {
    let mut builder = DisplayListBuilder::new();
    builder.append(
        &DrawEllipse {
            rect: IntRect::new(2, 3, 4, 5),
            color: Color::from_rgb(255, 0, 0),
            thickness: 1,
        },
        &[],
        ContextRef::default(),
    );
    let tape = builder.finish();
    // The upstream generic validator accepts this record; our explicitly
    // restricted painter declines it before creating or touching a surface.
    if validate_tape(&tape.bytes, tape.command_runs.as_slice().as_bytes()).is_err() {
        return false;
    }
    if unsafe { render_rect_tape(&tape, pixels, count) } {
        return false;
    }
    let mut corrupted = tape;
    corrupted.bytes[0] = 255;
    !unsafe { render_rect_tape(&corrupted, pixels, count) }
}

// Paint-only bridge: geometry placement and containing-block basis belong
// to the fixture. Actual computed colors/widths come from the native
// parsed-DOM cascade. No claim of browser layout or compositor IPC.
pub(crate) fn paint_css_fixture(width: i32, colors: [[u8; 4]; 2]) {
    const W: usize = 127;
    const H: usize = 61;
    const STRIDE: usize = 131;
    const PAD: u32 = 0xdeadbeef;
    let mut pixels = vec![PAD; STRIDE * H];
    let mut builder = DisplayListBuilder::new();
    let fill = |rect, color| FillRect {
        rect,
        color,
        compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
        background_color_animation_effect: EffectNodeIndex::NONE,
    };
    let [green, amber] = colors.map(|[r, g, b, a]| Color::from_rgba(r, g, b, a));
    builder.append(
        &fill(IntRect::new(0, 0, W as i32, H as i32), Color::from_rgb(255, 255, 255)),
        &[],
        ContextRef::default(),
    );
    builder.append(&fill(IntRect::new(3, 4, width, 22), green), &[], ContextRef::default());
    builder.append(&fill(IntRect::new(71, 33, 35, 20), amber), &[], ContextRef::default());
    // SAFETY: vector owns the exact writable, exclusive stride*height surface.
    assert!(unsafe { render_rect_tape(&builder.finish(), pixels.as_mut_ptr(), pixels.len()) });

    // Expected pixels come from fixture geometry and declarations, not the
    // result of the cascade or rasterizer. Check every row and its padding.
    let expected = |x, y| {
        if (3..63).contains(&x) && (4..26).contains(&y) {
            [37, 128, 75, 255]
        } else if (71..106).contains(&x) && (33..53).contains(&y) {
            [252, 186, 3, 255]
        } else {
            [255; 4]
        }
    };
    for (y, row) in pixels.as_chunks::<STRIDE>().0.iter().enumerate() {
        for (x, pixel) in row[..W].iter().enumerate() {
            assert_eq!(pixel.to_le_bytes(), expected(x, y));
        }
        assert!(row[W..].iter().all(|&pixel| pixel == PAD));
    }

    emit_guest_png("css-cascade-paint", &pixels, expected);
    println!(
        "r9 actual CSS cascade paint: computed values, native replay and PNG pixel readback ok"
    );
}

// Encode the verified surface with the pinned PNG encoder, decode it back,
// check every pixel again, and emit the capture for the host smoke lane.
pub(crate) fn emit_guest_png(
    name: &str,
    pixels: &[u32],
    expected: impl Fn(usize, usize) -> [u8; 4],
) {
    emit_guest_png_sized(name, pixels, SurfaceSize::FIXTURE, expected);
}

fn emit_guest_png_sized(
    name: &str,
    pixels: &[u32],
    size: SurfaceSize,
    expected: impl Fn(usize, usize) -> [u8; 4],
) {
    use libgfx_rust::png_encoder::{PNGEncodeOptions, png_rust_encode};
    use std::io::Cursor;
    assert!(size.valid(pixels.len()));
    let (w, h, stride) = (size.width as usize, size.height as usize, size.stride);
    assert_eq!(pixels.len(), stride * h);
    unsafe extern "C" fn append(ctx: *mut c_void, data: *const u8, len: usize) -> bool {
        // SAFETY: synchronous encoder callback lends live bytes; ctx is our vector.
        let bytes = unsafe { ak::slice_from_raw_parts(data, len) };
        let output = unsafe { &mut *ctx.cast::<Vec<u8>>() };
        output.extend_from_slice(bytes);
        true
    }
    let options = PNGEncodeOptions {
        icc_profile: core::ptr::null(),
        icc_profile_len: 0,
        has_cicp: false,
        cicp_color_primaries: 0,
        cicp_transfer_function: 0,
        cicp_matrix_coefficients: 0,
        cicp_video_full_range_flag: 0,
        fast: false,
        premultiplied: true,
    };
    let mut bytes = Vec::<u8>::new();
    // SAFETY: native RGBA pixels, valid dimensions and full stride coverage; synchronous sink.
    assert!(unsafe {
        png_rust_encode(
            pixels.as_ptr().cast(),
            w as u32,
            h as u32,
            stride * 4,
            false,
            &raw const options,
            (&raw mut bytes).cast(),
            append,
        )
    });
    assert!(bytes.len() <= 4096);
    let mut reader = png::Decoder::new(Cursor::new(&bytes)).read_info().unwrap();
    assert_eq!(
        (
            reader.info().width,
            reader.info().height,
            reader.info().color_type,
            reader.info().bit_depth
        ),
        (
            w as u32,
            h as u32,
            png::ColorType::Rgba,
            png::BitDepth::Eight
        )
    );
    let mut decoded = vec![0; w * h * 4];
    let frame = reader.next_frame(&mut decoded).unwrap();
    assert_eq!(frame.buffer_size(), decoded.len());
    reader.finish().unwrap();
    for (index, pixel) in decoded.as_chunks::<4>().0.iter().enumerate() {
        assert_eq!(*pixel, expected(index % w, index / w));
    }
    use std::fmt::Write;
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        write!(&mut hex, "{byte:02x}").unwrap();
    }
    println!("r9 guest-png {name} {hex}");
}

// Box-model bridge (#349): every offset and extent below was computed by the
// caller from actual cascaded margin/border/padding/width/height longhands.
// Margin area stays canvas-white; border sides paint in their cascaded
// colors; background covers the padding box (and therefore the content box,
// as in CSS). Single block box only: no margin collapsing, no auto sizing,
// no retained layout tree is claimed.
pub(crate) struct BoxModelPaint {
    // [margin_left, margin_top, border_left, border_right, border_top,
    //  border_bottom, padding_left, padding_right, padding_top,
    //  padding_bottom, content_width, content_height]
    pub geometry: [i32; 12],
    // [background, border_top, border_right, border_bottom, border_left]
    pub colors: [[u8; 4]; 5],
}

pub(crate) fn paint_box_model_fixture(paint: BoxModelPaint) {
    const W: usize = 127;
    const H: usize = 61;
    const STRIDE: usize = 131;
    const PAD: u32 = 0xdeadbeef;
    let [ml, mt, bl, br, bt, bb, pl, pr, pt, pb, cw, ch] = paint.geometry;
    assert!(paint.geometry.iter().all(|&v| (0..=64).contains(&v)));
    let border_x = ml;
    let border_y = mt;
    let border_w = bl + pl + cw + pr + br;
    let border_h = bt + pt + ch + pb + bb;
    assert!(border_x + border_w <= W as i32 && border_y + border_h <= H as i32);
    let pad_x = border_x + bl;
    let pad_y = border_y + bt;
    let pad_w = pl + cw + pr;
    let pad_h = pt + ch + pb;
    let [background, top, right, bottom, left] =
        paint.colors.map(|[r, g, b, a]| Color::from_rgba(r, g, b, a));
    let mut pixels = vec![PAD; STRIDE * H];
    let mut builder = DisplayListBuilder::new();
    let fill = |rect, color| FillRect {
        rect,
        color,
        compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
        background_color_animation_effect: EffectNodeIndex::NONE,
    };
    let rects = [
        (IntRect::new(0, 0, W as i32, H as i32), Color::from_rgb(255, 255, 255)),
        (IntRect::new(border_x, border_y, border_w, bt), top),
        (IntRect::new(border_x, border_y + border_h - bb, border_w, bb), bottom),
        (IntRect::new(border_x, pad_y, bl, pad_h), left),
        (IntRect::new(pad_x + pad_w, pad_y, br, pad_h), right),
        (IntRect::new(pad_x, pad_y, pad_w, pad_h), background),
    ];
    for (rect, color) in rects {
        builder.append(&fill(rect, color), &[], ContextRef::default());
    }
    // SAFETY: vector owns the exact writable, exclusive stride*height surface.
    assert!(unsafe { render_rect_tape(&builder.finish(), pixels.as_mut_ptr(), pixels.len()) });

    // Expected pixels are derived from the declared stylesheet values in the
    // caller, independently of the cascade result and the rasterizer:
    // margin (9,3), border L2 R3 T2 B4, padding L8 R6 T4 B7, content 40x18.
    let expected = |x: usize, y: usize| -> [u8; 4] {
        let (x, y) = (x as i32, y as i32);
        if (11..65).contains(&x) && (5..34).contains(&y) {
            [37, 128, 75, 255]
        } else if (9..68).contains(&x) && (3..5).contains(&y) {
            [185, 28, 28, 255]
        } else if (9..68).contains(&x) && (34..38).contains(&y) {
            [109, 40, 217, 255]
        } else if (9..11).contains(&x) && (5..34).contains(&y) {
            [252, 186, 3, 255]
        } else if (65..68).contains(&x) && (5..34).contains(&y) {
            [29, 78, 216, 255]
        } else {
            [255; 4]
        }
    };
    for (y, row) in pixels.as_chunks::<STRIDE>().0.iter().enumerate() {
        for (x, pixel) in row[..W].iter().enumerate() {
            assert_eq!(pixel.to_le_bytes(), expected(x, y), "pixel {x},{y}");
        }
        assert!(row[W..].iter().all(|&pixel| pixel == PAD));
    }
    emit_guest_png("css-box-model-paint", &pixels, expected);
    println!(
        "r9 actual CSS box model paint: computed margin/border/padding geometry, native replay and PNG pixel readback ok"
    );
}

pub(crate) fn paint_layout_fixture(actual: &[(IntRect, [u8; 4])]) {
    // Independent expected coordinates for the fixture: three actual
    // upstream transformed boxes, not derived from the output geometry.
    let expected = |x, y| {
        if (3..33).contains(&x) && (4..19).contains(&y) {
            [37, 128, 75, 255]
        } else if (77..107).contains(&x) && (38..53).contains(&y) {
            [252, 186, 3, 255]
        } else if (20..50).contains(&x) && (38..53).contains(&y) {
            [18, 52, 86, 255]
        } else {
            [255; 4]
        }
    };
    paint_layout_rects("css-layout-primitives", actual, expected);
    println!(
        "r9 actual CSS layout primitives: replaced sizing and writing-mode geometry through replay and PNG ok"
    );
}

fn paint_layout_rects(
    name: &str,
    actual: &[(IntRect, [u8; 4])],
    expected: impl Fn(usize, usize) -> [u8; 4],
) {
    const W: usize = 127;
    const H: usize = 61;
    const STRIDE: usize = 131;
    const PAD: u32 = 0xdeadbeef;
    let mut pixels = vec![PAD; STRIDE * H];
    let mut builder = DisplayListBuilder::new();
    let fill = |rect, color| FillRect {
        rect,
        color,
        compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
        background_color_animation_effect: EffectNodeIndex::NONE,
    };
    builder.append(
        &fill(IntRect::new(0, 0, W as i32, H as i32), Color::from_rgb(255, 255, 255)),
        &[],
        ContextRef::default(),
    );
    for &(rect, [r, g, b, a]) in actual {
        builder.append(&fill(rect, Color::from_rgba(r, g, b, a)), &[], ContextRef::default());
    }
    // SAFETY: vector owns the exact writable, exclusive stride*height surface.
    assert!(unsafe { render_rect_tape(&builder.finish(), pixels.as_mut_ptr(), pixels.len()) });

    // Independently supplied expected pixels; check row padding as well.
    for (y, row) in pixels.as_chunks::<STRIDE>().0.iter().enumerate() {
        for (x, pixel) in row[..W].iter().enumerate() {
            assert_eq!(pixel.to_le_bytes(), expected(x, y));
        }
        assert!(row[W..].iter().all(|&pixel| pixel == PAD));
    }

    emit_guest_png(name, &pixels, expected);
}


// The native guest's actual retained layout cells determine the border and
// padding rectangles. The known solid two-sided fixture needs no full
// paint tree or cross-process resource transport.
pub(crate) fn paint_root_cells(
    cells: &crate::layout::used_values::RootInputCells,
    view: crate::css::computed_value_views::ComputedValuesView<'_>,
) {
    use crate::layout::used_values::BoxMetricCells;
    let sides = cells.box_sides();
    let border = sides.border_box_edges();
    let x = cells.margins().left.to_int();
    let y = cells.margins().top.to_int();
    let w = cells.border_box_inline_size(false).to_int();
    let h = cells.border_box_block_size(false).to_int();
    let top = border.top.to_int();
    let right = border.right.to_int();
    let left = border.left.to_int();
    let bottom = border.bottom.to_int();
    assert_eq!((left, bottom), (0, 0));
    let rgba = |color: u32| {
        let [a, r, g, b] = color.to_be_bytes();
        [r, g, b, a]
    };
    let rects = [
        (IntRect::new(x, y, w, top), rgba(view.border_top_color())),
        (
            IntRect::new(x + w - right, y + top, right, h - top),
            rgba(view.border_right_color()),
        ),
        (
            IntRect::new(x, y + top, w - right, h - top),
            rgba(view.background_color()),
        ),
    ];
    // Expected pixel boundaries are independent of the returned geometry:
    // margin 10,2; min-width wins at 84; L/R padding 4,6; R border 5;
    // top border 1 and padding 5, bottom padding 3, content height 48.
    let expected = |x, y| {
        if ((10..109).contains(&x) && y == 2) || ((104..109).contains(&x) && (3..59).contains(&y)) {
            [18, 52, 86, 255]
        } else if (10..104).contains(&x) && (3..59).contains(&y) {
            [171, 205, 239, 255]
        } else {
            [255; 4]
        }
    };
    paint_layout_rects("css-retained-layout-cells", &rects, expected);
    println!("r9 actual retained layout cells: min-max geometry, native replay and PNG ok");
}

// Two adjacent retained boxes at the actual collapsed-margin positions.
pub(crate) fn paint_sibling_flow(boxes: &[(i32, i32, i32, i32, u32, u32)]) {
    let rgba = |color: u32| {
        let [a, r, g, b] = color.to_be_bytes();
        [r, g, b, a]
    };
    let rectangles: Vec<_> = boxes
        .iter()
        .flat_map(|&(x, y, w, h, border, background)| {
            [
                (IntRect::new(x, y, w, 1), rgba(border)),
                (IntRect::new(x, y + 1, w, h - 1), rgba(background)),
            ]
        })
        .collect();
    let expected = |x, y| {
        if ((6..86).contains(&x) && y == 3) || ((20..100).contains(&x) && y == 22) {
            [18, 52, 86, 255]
        } else if ((6..86).contains(&x) && (4..16).contains(&y))
            || ((20..100).contains(&x) && (23..38).contains(&y))
        {
            [171, 205, 239, 255]
        } else {
            [255; 4]
        }
    };
    paint_layout_rects("css-sibling-block-flow", &rectangles, expected);
    println!("r9 actual sibling block flow: collapsed margins, native replay and PNG ok");
}

// Restricted two independent retained text lines. The upstream recorder
// packs real shaped glyphs into DrawGlyphRun; replay dispatches the tape
// through the native SkCanvas adapter, not a parallel paint loop.
pub(crate) fn paint_dom_text(runs: &[(crate::layout::line_glyphs::GlyphData, f32, f32, u32)]) {
    use crate::layout::glyph_payload::CommandPayloadBuilder;
    let mut builder = DisplayListBuilder::new();
    builder.append(
        &FillRect {
            rect: IntRect::new(0, 0, 127, 61),
            color: Color::from_rgb(255, 255, 255),
            compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
            background_color_animation_effect: EffectNodeIndex::NONE,
        },
        &[],
        ContextRef::default(),
    );
    let font = &runs[0].0.font;
    for (run, x, y, color) in runs {
        assert_eq!(run.font.id(), font.id());
        let mut payload = CommandPayloadBuilder::new::<DrawGlyphRun>(&builder);
        let glyphs =
            payload.append_objects(run.glyphs.placed().filter(|g| g.glyph.should_paint()).map(
                |g| DisplayListGlyph {
                    position: FloatPoint { x: g.x, y: g.y },
                    glyph_id: u32::from(g.glyph.glyph_id),
                },
            ));
        let [a, r, g, b] = color.to_be_bytes();
        let rect = IntRect::new(*x as i32, (*y - 18.0) as i32, run.width.ceil() as i32, 24);
        builder.append(
            &DrawGlyphRun {
                stroke_width: 0.0,
                font_id: FontResourceId(font.id().0),
                glyphs,
                rect,
                glyph_bounding_rect: rect,
                translation: FloatPoint { x: *x, y: *y },
                scale: 1.0,
                horizontal_scale: run.horizontal_scale,
                color: Color::from_rgba(r, g, b, a),
                orientation: GlyphRunOrientation::Horizontal,
                font_smoothing: FontSmoothing::Auto,
            },
            payload.inline_data(),
            ContextRef::default(),
        );
    }
    let tape = builder.finish();
    assert!(!admit_rect_tape(&tape));
    assert!(!admit_tape(&tape, Some(FontResourceId(font.id().0 ^ 1))));
    let mut pixels = vec![0xdeadbeef; 131 * 61];
    // SAFETY: exact live exclusive pixel buffer and retained font.
    assert!(unsafe { render_tape(&tape, pixels.as_mut_ptr(), pixels.len(), Some(font)) });
    let mut coverage = [0usize; 2];
    for y in 0..61 {
        for x in 0..127 {
            let pixel = pixels[y * 131 + x];
            if pixel != 0xffffffff {
                // Independent bounded coverage oracle for the two 16px
                // monochrome lines, not merely a nonblank surface.
                let line = if (6..46).contains(&x) && (5..24).contains(&y) {
                    0
                } else if (20..70).contains(&x) && (29..48).contains(&y) {
                    1
                } else {
                    panic!("unexpected text pixel {x},{y} {pixel:x}");
                };
                assert_eq!(pixel.to_le_bytes()[3], 255);
                coverage[line] += 1;
            }
        }
        assert!(
            pixels[y * 131 + 127..(y + 1) * 131]
                .iter()
                .all(|&v| v == 0xdeadbeef)
        );
    }
    assert!(coverage.iter().all(|&n| n > 80));
    emit_guest_png("css-dom-text-lines", &pixels, |x, y| {
        pixels[y * 131 + x].to_le_bytes()
    });
    println!("r9 actual DOM text lines: original shaping, line metrics and native glyph replay ok");
}

// Same retained line and block geometry that sized the DOM nodes are used
// for both background and text. The original glyph emission routine
// determines the absolute baseline and bounding rectangle.
pub(crate) struct IntegratedTextBox {
    pub border: IntRect,
    pub top_border: i32,
    pub border_color: u32,
    pub background: u32,
    pub foreground: u32,
    pub glyphs: crate::layout::line_glyphs::GlyphData,
    pub line: crate::layout::line_records::LineRecord,
    pub content: libweb_css_parser::css::css_pixels::FfiCssPixelPoint,
}

pub(crate) fn paint_integrated_text_flow(boxes: &[IntegratedTextBox]) {
    use crate::layout::{glyph_emission::emission_of_glyphs, glyph_payload::CommandPayloadBuilder};
    use libweb_css_parser::css::css_pixels::{CssPixelRect, CssPixels};
    let px = CssPixels::nearest_value_for;
    let mut builder = DisplayListBuilder::new();
    let color = |argb: u32| {
        let [a, r, g, b] = argb.to_be_bytes();
        Color::from_rgba(r, g, b, a)
    };
    let fill = |rect, color| FillRect {
        rect,
        color,
        compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
        background_color_animation_effect: EffectNodeIndex::NONE,
    };
    builder.append(
        &fill(IntRect::new(0, 0, 127, 61), Color::from_rgb(255, 255, 255)),
        &[],
        ContextRef::default(),
    );
    let font = &boxes[0].glyphs.font;
    for b in boxes {
        assert_eq!(font.id(), b.glyphs.font.id());
        let r = b.border;
        builder.append(
            &fill(
                IntRect::new(r.x, r.y, r.width, b.top_border),
                color(b.border_color),
            ),
            &[],
            ContextRef::default(),
        );
        builder.append(
            &fill(
                IntRect::new(r.x, r.y + b.top_border, r.width, r.height - b.top_border),
                color(b.background),
            ),
            &[],
            ContextRef::default(),
        );
        let line = &b.line;
        let absolute = CssPixelRect::new(
            b.content.x + line.rect.x,
            b.content.y + line.rect.y,
            line.rect.width,
            line.rect.height,
        );
        let device = IntRect::new(
            absolute.x.to_int(),
            absolute.y.to_int(),
            absolute.width.to_float().ceil() as i32,
            absolute.height.to_float().ceil() as i32,
        );
        let bounds = FloatRect::from_array(libgfx_rust::text_layout::glyph_run_bounding_box(
            font,
            &b.glyphs.glyphs,
            1.0,
        ));
        let emission = emission_of_glyphs(
            bounds,
            line.baseline,
            line.writing_mode,
            absolute,
            device,
            1.0,
        );
        assert_eq!(emission.baseline_start.x, b.content.x.to_float());
        assert_eq!(
            emission.baseline_start.y,
            (b.content.y + px(17.5)).to_float()
        );
        let mut payload = CommandPayloadBuilder::new::<DrawGlyphRun>(&builder);
        let glyphs = payload.append_objects(
            b.glyphs
                .glyphs
                .placed()
                .filter(|g| g.glyph.should_paint())
                .map(|g| DisplayListGlyph {
                    position: FloatPoint { x: g.x, y: g.y },
                    glyph_id: u32::from(g.glyph.glyph_id),
                }),
        );
        builder.append(
            &DrawGlyphRun {
                stroke_width: 0.0,
                font_id: FontResourceId(font.id().0),
                glyphs,
                rect: device,
                glyph_bounding_rect: emission.glyph_bounding_rect,
                translation: emission.baseline_start,
                scale: 1.0,
                horizontal_scale: b.glyphs.horizontal_scale,
                color: color(b.foreground),
                orientation: emission.orientation,
                font_smoothing: FontSmoothing::Auto,
            },
            payload.inline_data(),
            ContextRef::default(),
        );
    }
    let tape = builder.finish();
    let mut pixels = vec![0xdeadbeef; 131 * 61];
    // SAFETY: exclusive live pixel buffer and the actual retained local font.
    assert!(unsafe { render_tape(&tape, pixels.as_mut_ptr(), pixels.len(), Some(font)) });
    let mut text_coverage = [0usize; 2];
    for y in 0..61 {
        for x in 0..127 {
            let actual = pixels[y * 131 + x].to_le_bytes();
            let in_first = (6..89).contains(&x) && (1..28).contains(&y);
            let in_second = (20..103).contains(&x) && (29..56).contains(&y);
            let base = if (in_first && y == 1) || (in_second && y == 29) {
                [18, 52, 86, 255]
            } else if in_first || in_second {
                [171, 205, 239, 255]
            } else {
                [255; 4]
            };
            if actual != base {
                let index = if (9..49).contains(&x) && (6..24).contains(&y) {
                    0
                } else if (23..73).contains(&x) && (34..52).contains(&y) {
                    1
                } else {
                    panic!("unexpected integrated glyph pixel {x},{y} {actual:?}");
                };
                assert_eq!(base, [171, 205, 239, 255]);
                assert!(
                    actual[0] >= 18
                        && actual[0] <= 171
                        && actual[1] >= 52
                        && actual[1] <= 205
                        && actual[2] >= 86
                        && actual[2] <= 239
                        && actual[3] == 255
                );
                text_coverage[index] += 1;
            }
        }
        assert!(
            pixels[y * 131 + 127..(y + 1) * 131]
                .iter()
                .all(|&v| v == 0xdeadbeef)
        );
    }
    assert!(text_coverage.iter().all(|&n| n > 80));
    emit_guest_png("css-integrated-text-flow", &pixels, |x, y| {
        pixels[y * 131 + x].to_le_bytes()
    });
    println!("r9 actual integrated text flow: auto blocks, retained lines and glyph emission ok");
}

pub(crate) struct DocumentBox {
    pub rect: IntRect,
    pub background: u32,
    pub foreground: u32,
    pub border_widths: [i32; 4],
    pub border_color: Option<u32>,
    pub content: libweb_css_parser::css::css_pixels::FfiCssPixelPoint,
    pub text: Vec<crate::layout::line_records::FragmentRecord>,
}

#[derive(Clone, Copy)]
pub(crate) enum DocumentScene {
    Plain,
    Wrapped,
    Fetched,
    FetchedMulti,
    FetchedFixed,
    FetchedAligned,
}

impl DocumentScene {
    pub(crate) fn wrapped(self) -> bool {
        !matches!(self, Self::Plain)
    }
    pub(crate) fn multi(self) -> bool {
        matches!(
            self,
            Self::FetchedMulti | Self::FetchedFixed | Self::FetchedAligned
        )
    }
    pub(crate) fn fixed(self) -> bool {
        matches!(self, Self::FetchedFixed)
    }
    pub(crate) fn aligned(self) -> bool {
        matches!(self, Self::FetchedAligned)
    }
    fn fetched(self) -> bool {
        matches!(
            self,
            Self::Fetched | Self::FetchedMulti | Self::FetchedFixed | Self::FetchedAligned
        )
    }
}

// Replay the computed document border box. Opaque uniform square
// sides allow disjoint strips (the corners require no color join).
fn append_document_background(builder: &mut DisplayListBuilder, b: &DocumentBox) {
    let mut fill = |rect, argb: u32| {
        let [a, r, g, blue] = argb.to_be_bytes();
        builder.append(
            &FillRect {
                rect,
                color: Color::from_rgba(r, g, blue, a),
                compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
                background_color_animation_effect: EffectNodeIndex::NONE,
            },
            &[],
            ContextRef::default(),
        );
    };
    fill(b.rect, b.background);
    if let Some(color) = b.border_color {
        let [top, right, bottom, left] = b.border_widths;
        let IntRect {
            x,
            y,
            width,
            height,
        } = b.rect;
        let inner_height = height - top - bottom;
        assert!(inner_height >= 0 && width >= left + right);
        for rect in [
            IntRect::new(x, y, width, top),
            IntRect::new(x, y + height - bottom, width, bottom),
            IntRect::new(x, y + top, left, inner_height),
            IntRect::new(x + width - right, y + top, right, inner_height),
        ] {
            if rect.width > 0 && rect.height > 0 {
                fill(rect, color);
            }
        }
    }
}

fn record_document_flow(
    boxes: &[DocumentBox],
    width: i32,
    height: i32,
    fetched: bool,
    canvas: u32,
) -> (RecordedDisplayList, Vec<(FontResourceId, &FontHandle)>) {
    use crate::layout::{glyph_emission::emission_of_glyphs, glyph_payload::CommandPayloadBuilder};
    use libweb_css_parser::css::css_pixels::CssPixelRect;
    let mut builder = DisplayListBuilder::new();
    let color = |argb: u32| {
        let [a, r, g, b] = argb.to_be_bytes();
        Color::from_rgba(r, g, b, a)
    };
    let fill = |rect, color| FillRect {
        rect,
        color,
        compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
        background_color_animation_effect: EffectNodeIndex::NONE,
    };
    builder.append(
        &fill(IntRect::new(0, 0, width, height), color(canvas)),
        &[],
        ContextRef::default(),
    );
    let mut fonts: Vec<(FontResourceId, &FontHandle)> = Vec::new();
    for b in boxes {
        append_document_background(&mut builder, b);
        for fragment in &b.text {
            let run = fragment.glyph_run.as_ref().unwrap();
            let font_id =
                if let Some((id, _)) = fonts.iter().find(|(_, font)| font.id() == run.font.id()) {
                    *id
                } else {
                    assert!(fonts.len() < 2, "bounded document font profile");
                    let id = if fetched {
                        FontResourceId(17777 + fonts.len() as u64)
                    } else {
                        FontResourceId(run.font.id().0)
                    };
                    fonts.push((id, &run.font));
                    id
                };
            let (x, y) = fragment.offset();
            let (w, h) = fragment.size();
            let absolute = CssPixelRect::new(b.content.x + x, b.content.y + y, w, h);
            let device = IntRect::new(
                absolute.x.to_int(),
                absolute.y.to_int(),
                absolute.width.to_float().ceil() as i32,
                absolute.height.to_float().ceil() as i32,
            );
            let emission = emission_of_glyphs(
                run.bounding_box,
                fragment.baseline,
                fragment.writing_mode,
                absolute,
                device,
                1.0,
            );
            assert_eq!(emission.baseline_start.x, (b.content.x + x).to_float());
            let mut payload = CommandPayloadBuilder::new::<DrawGlyphRun>(&builder);
            let objects =
                payload.append_objects(run.glyphs.placed().filter(|g| g.glyph.should_paint()).map(
                    |g| DisplayListGlyph {
                        position: FloatPoint { x: g.x, y: g.y },
                        glyph_id: u32::from(g.glyph.glyph_id),
                    },
                ));
            builder.append(
                &DrawGlyphRun {
                    stroke_width: 0.0,
                    font_id,
                    glyphs: objects,
                    rect: device,
                    glyph_bounding_rect: emission.glyph_bounding_rect,
                    translation: emission.baseline_start,
                    scale: 1.0,
                    horizontal_scale: run.horizontal_scale,
                    color: color(b.foreground),
                    orientation: emission.orientation,
                    font_smoothing: FontSmoothing::Auto,
                },
                payload.inline_data(),
                ContextRef::default(),
            );
        }
    }
    (builder.finish(), fonts)
}

pub(crate) fn paint_document_flow(boxes: &[DocumentBox], scene: DocumentScene) {
    let wrapped = scene.wrapped();
    let (tape, fonts) = record_document_flow(boxes, 127, 61, scene.fetched(), 0xffffffff);
    let mut pixels = vec![0xdeadbeef; 131 * 61];
    // SAFETY: exclusive full-stride surface and retained same-process font.
    assert!(unsafe {
        render_tape_resources(
            &tape,
            pixels.as_mut_ptr(),
            pixels.len(),
            &fonts,
            SurfaceSize::FIXTURE,
        )
    });
    let mut coverage = [0usize; 3];
    assert_eq!(fonts.len(), if scene.multi() { 2 } else { 1 });
    let middle_end = if scene.fixed() {
        34
    } else if wrapped && !scene.multi() {
        38
    } else {
        30
    };
    let root_end = if scene.fixed() {
        56
    } else if scene.multi() {
        52
    } else {
        60
    };
    let leaf_end = middle_end - 2;
    let (root, middle, sibling) = match scene {
        DocumentScene::Plain | DocumentScene::Wrapped => (
            [220, 230, 239, 255],
            [116, 149, 179, 255],
            [36, 56, 74, 255],
        ),
        DocumentScene::Fetched
        | DocumentScene::FetchedMulti
        | DocumentScene::FetchedFixed
        | DocumentScene::FetchedAligned => (
            [244, 228, 200, 255],
            [137, 181, 160, 255],
            [60, 83, 96, 255],
        ),
    };
    for y in 0..61 {
        for x in 0..127 {
            let base = match (x, y) {
                (4..=63, 4..) if y < leaf_end => [255; 4],
                (2..=65, 2..) if y < middle_end => middle,
                (2..=81, _) if y >= middle_end && y < root_end - 2 => sibling,
                (..=83, _) if y < root_end => root,
                _ => [255; 4],
            };
            let actual = pixels[y * 131 + x].to_le_bytes();
            if actual != base {
                let (i, foreground) = if scene.aligned() {
                    // Independent bounds, not a rerender or reuse of the
                    // computed alignment: centered/right/end glyphs may
                    // only ink these separated horizontal regions.
                    match (x, y) {
                        (14..=55, 4..=15) => (0, [18, 52, 86, 255]),
                        (26..=63, 16..=27) => (1, [18, 52, 86, 255]),
                        (30..=81, 32..=47) => (2, [170, 187, 204, 255]),
                        _ => panic!("unexpected aligned glyph pixel {x},{y} {actual:?}"),
                    }
                } else {
                    match (scene.multi(), wrapped, x, y) {
                        (true, true, 4..=45, 4..=15) => (0, [18, 52, 86, 255]),
                        (true, true, 4..=45, 16..=27) => (1, [18, 52, 86, 255]),
                        (true, true, 4..=53, y)
                            if (middle_end + 2..middle_end + 18).contains(&y) =>
                        {
                            (2, [170, 187, 204, 255])
                        }
                        (true, _, _, _) => {
                            panic!("unexpected multi-font glyph pixel {x},{y} {actual:?}")
                        }
                        (false, true, 4..=53, 4..=19) => (0, [18, 52, 86, 255]),
                        (false, true, 4..=53, 20..=35) => (1, [18, 52, 86, 255]),
                        (false, true, 4..=53, 40..=55) => (2, [170, 187, 204, 255]),
                        (false, false, 4..=52, 8..=25) => (0, [18, 52, 86, 255]),
                        (false, false, 4..=52, 36..=53) => (1, [170, 187, 204, 255]),
                        (false, true, _, _) => {
                            panic!("unexpected wrapped document glyph pixel {x},{y} {actual:?}");
                        }
                        (false, false, _, _) => {
                            panic!("unexpected document glyph pixel {x},{y} {actual:?}");
                        }
                    }
                };
                assert!((0..4).all(|c| {
                    (base[c].min(foreground[c])..=base[c].max(foreground[c])).contains(&actual[c])
                }));
                coverage[i] += 1;
            }
        }
        assert!(
            pixels[y * 131 + 127..(y + 1) * 131]
                .iter()
                .all(|&v| v == 0xdeadbeef)
        );
    }
    assert!(
        coverage[..if wrapped { 3 } else { 2 }]
            .iter()
            .all(|&n| n > if scene.multi() { 45 } else { 80 })
    );
    if scene.multi() {
        assert!(coverage[0] < coverage[2] && coverage[1] < coverage[2]);
    }
    emit_guest_png(
        match scene {
            DocumentScene::Plain => "css-document-tree",
            DocumentScene::Wrapped => "css-document-wrapped-tree",
            DocumentScene::Fetched => "css-fetched-document",
            DocumentScene::FetchedMulti => "css-fetched-multi-document",
            DocumentScene::FetchedFixed => "css-fetched-fixed-document",
            DocumentScene::FetchedAligned => "css-fetched-aligned-document",
        },
        &pixels,
        |x, y| pixels[y * 131 + x].to_le_bytes(),
    );
    match scene {
        DocumentScene::Wrapped => println!(
            "r9 actual wrapped document tree: retained fragments, recursive auto height and native replay ok"
        ),
        DocumentScene::Plain => {
            println!(
                "r9 actual document tree: nested auto blocks, inherited text and native replay ok"
            );
        }
        DocumentScene::Fetched
        | DocumentScene::FetchedMulti
        | DocumentScene::FetchedFixed
        | DocumentScene::FetchedAligned => {
            // Retain the actual computed layout tape and its font. The
            // separate service receives these bytes, not a client screenshot.
            let packed: Vec<u32> = pixels
                .as_chunks::<131>()
                .0
                .iter()
                .flat_map(|row| row[..127].iter().copied())
                .collect();
            crate::compositor_probe::render_fetched_compositor(
                &tape,
                &fonts,
                &packed,
                if scene.fixed() {
                    crate::compositor_probe::FetchedFrame::Fixed
                } else if scene.aligned() {
                    crate::compositor_probe::FetchedFrame::Aligned
                } else if scene.multi() {
                    crate::compositor_probe::FetchedFrame::Multi
                } else {
                    crate::compositor_probe::FetchedFrame::Text
                },
            )
            .expect("actual fetched document through native compositor");
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ColorReftest {
    Rgb,
    Hwb,
    Oklch,
}

impl ColorReftest {
    pub(crate) fn rows(self) -> usize {
        match self {
            Self::Rgb => 4,
            Self::Hwb => 8,
            Self::Oklch => 7,
        }
    }
}

pub(crate) fn paint_fetched_color_reftest(
    boxes: &[DocumentBox],
    canvas: u32,
    profile: ColorReftest,
    reference: bool,
) {
    let size = SurfaceSize {
        width: 240,
        height: 30 + profile.rows() as i32 * 20,
        stride: 240,
    };
    let (tape, fonts) = record_document_flow(boxes, size.width, size.height, true, canvas);
    assert_eq!(fonts.len(), 1);
    let pixels = render_resource_frame(&tape, size.width, size.height, &fonts)
        .expect("native reftest display list");
    let expected: &[[u8; 4]] = match profile {
        ColorReftest::Rgb => &[[255, 30, 40, 255], [255; 4], [0, 255, 153, 255], [255; 4]],
        ColorReftest::Oklch => &[
            [0, 128, 0, 255],
            [59, 81, 211, 255],
            [0, 128, 0, 255],
            [255; 4],
            [102, 102, 102, 255],
            [255; 4],
            [255; 4],
        ],
        ColorReftest::Hwb => &[
            [102, 102, 102, 255],
            [191, 255, 191, 255],
            [191, 255, 191, 255],
            [255; 4],
            [255, 191, 191, 255],
            [102, 255, 102, 255],
            [191, 255, 191, 255],
            [255; 4],
        ],
    };
    let mut ink = vec![0usize; profile.rows()];
    for (i, pixel) in pixels.iter().enumerate() {
        let (x, y) = (i % size.stride, i / size.stride);
        let base = if (8..208).contains(&x) && (8..8 + profile.rows() * 20).contains(&y) {
            expected[(y - 8) / 20]
        } else {
            [255; 4]
        };
        let actual = pixel.to_le_bytes();
        if actual != base {
            assert!(
                (8..=20).contains(&x)
                    && (8..8 + profile.rows() * 20).contains(&y)
                    && (y - 8) % 20 < 16,
                "unexpected reftest pixel {x},{y}: {actual:?} vs {base:?}"
            );
            assert_eq!(actual[3], 255);
            assert!(
                (0..3).all(|c| actual[c] <= base[c]),
                "nonblack reftest glyph"
            );
            ink[(y - 8) / 20] += 1;
        }
    }
    assert!(ink.iter().all(|&n| n > 8), "all digits painted: {ink:?}");
    use crate::compositor_probe::FetchedFrame;
    let (name, frame) = match (profile, reference) {
        (ColorReftest::Rgb, false) => {
            ("css-fetched-color-input-document", FetchedFrame::ColorInput)
        }
        (ColorReftest::Rgb, true) => ("css-fetched-color-ref-document", FetchedFrame::ColorRef),
        (ColorReftest::Hwb, false) => ("css-fetched-hwb-input-document", FetchedFrame::HwbInput),
        (ColorReftest::Hwb, true) => ("css-fetched-hwb-ref-document", FetchedFrame::HwbRef),
        (ColorReftest::Oklch, false) => {
            ("css-fetched-oklch-input-document", FetchedFrame::OklchInput)
        }
        (ColorReftest::Oklch, true) => ("css-fetched-oklch-ref-document", FetchedFrame::OklchRef),
    };
    emit_guest_png_sized(name, &pixels, size, |x, y| {
        pixels[y * size.stride + x].to_le_bytes()
    });
    crate::compositor_probe::render_fetched_compositor(&tape, &fonts, &pixels, frame)
        .expect("native separate reftest compositor");
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum BoxesScene {
    Plain,
    Ua,
    Borders,
    Margins,
    Sizing,
    MinMax,
    AutoMargins,
}

pub(crate) fn paint_fetched_boxes(boxes: &[DocumentBox], scene: BoxesScene) {
    let size = SurfaceSize {
        width: 207,
        height: match scene {
            BoxesScene::Borders => 105,
            BoxesScene::Margins => 117,
            BoxesScene::Sizing | BoxesScene::MinMax | BoxesScene::AutoMargins => 144,
            _ => 85,
        },
        stride: 207,
    };
    let mut builder = DisplayListBuilder::new();
    let fill = |rect, color| FillRect {
        rect,
        color,
        compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
        background_color_animation_effect: EffectNodeIndex::NONE,
    };
    builder.append(
        &fill(
            IntRect::new(0, 0, size.width, size.height),
            Color::from_rgb(255, 255, 255),
        ),
        &[],
        ContextRef::default(),
    );
    for b in boxes {
        assert!(b.text.is_empty());
        append_document_background(&mut builder, b);
    }
    let tape = builder.finish();
    let reference =
        render_rect_frame(&tape, size.width, size.height).expect("actual native CSS box replay");
    let expected = |x, y| match scene {
        BoxesScene::Ua => match (x, y) {
            (12..=111, 8..=27) => [0, 128, 64, 255],
            (12..=171, 53..=72) => [255, 30, 40, 255],
            _ => [255; 4],
        },
        BoxesScene::Plain => match (x, y) {
            (4..=103, 4..=23) => [0, 128, 64, 255],
            (4..=163, 49..=68) => [255, 30, 40, 255],
            (_, 0..=72) => [224, 232, 240, 255],
            _ => [255; 4],
        },
        BoxesScene::Margins => match (x, y) {
            // Later sibling overlaps the preceding red box after two
            // negative margins collapse to the most negative value.
            (4..=123, 78..=95) => [252, 186, 3, 255],
            (8..=167, 64..=83) => [255, 30, 40, 255],
            (24..=195, 39..=58) => [29, 78, 216, 255],
            (10..=109, 7..=26) => [0, 128, 64, 255],
            (_, 0..=104) => [224, 232, 240, 255],
            _ => [255; 4],
        },
        BoxesScene::AutoMargins => match (x, y) {
            (53..=146, 6..=25) => [0, 128, 64, 255],
            (104..=183, 26..=47) => [29, 78, 216, 255],
            (16..=95, 48..=71) => [255, 30, 40, 255],
            (6..=193, 72..=93) => [252, 186, 3, 255],
            (6..=105, 94..=113) => [144, 32, 32, 255],
            (2..=197, 2..=129) => [224, 232, 240, 255],
            (0..=199, 0..=131) => [38, 50, 56, 255],
            _ => [255; 4],
        },
        BoxesScene::MinMax => match (x, y) {
            (8..=97, 8..=33) => [0, 128, 64, 255],
            (6..=99, 6..=35) => [144, 32, 32, 255],
            (8..=109, 38..=75) => [244, 228, 200, 255],
            (6..=111, 36..=77) => [29, 78, 216, 255],
            (7..=94, 79..=118) => [255, 30, 40, 255],
            (6..=95, 78..=119) => [38, 50, 56, 255],
            (2..=197, 2..=129) => [224, 232, 240, 255],
            (0..=199, 0..=131) => [38, 50, 56, 255],
            _ => [255; 4],
        },
        BoxesScene::Sizing => match (x, y) {
            (8..=97, 8..=33) => [0, 128, 64, 255],
            (6..=99, 6..=35) => [144, 32, 32, 255],
            (8..=109, 38..=75) => [244, 228, 200, 255],
            (6..=111, 36..=77) => [29, 78, 216, 255],
            (7..=192, 79..=106) => [255, 30, 40, 255],
            (6..=193, 78..=107) => [38, 50, 56, 255],
            (2..=197, 2..=129) => [224, 232, 240, 255],
            (0..=199, 0..=131) => [38, 50, 56, 255],
            _ => [255; 4],
        },
        BoxesScene::Borders => match (x, y) {
            (13..=116, 7..=30) => [0, 128, 64, 255],
            (9..=118, 6..=33) => [144, 32, 32, 255],
            (11..=197, 36..=62) => [224, 232, 240, 255],
            (9..=199, 34..=64) => [29, 78, 216, 255],
            (9..=168, 65..=84) => [255, 30, 40, 255],
            (5..=203, 2..=88) => [224, 232, 240, 255],
            (_, 0..=92) => [38, 50, 56, 255],
            _ => [255; 4],
        },
    };
    for (i, p) in reference.iter().enumerate() {
        assert_eq!(
            p.to_le_bytes(),
            expected(i % 207, i / 207),
            "actual definite block pixels"
        );
    }
    emit_guest_png_sized(
        match scene {
            BoxesScene::Ua => "css-fetched-ua-document",
            BoxesScene::Plain => "css-fetched-boxes-document",
            BoxesScene::Borders => "css-fetched-borders-document",
            BoxesScene::Margins => "css-fetched-margins-document",
            BoxesScene::Sizing => "css-fetched-sizing-document",
            BoxesScene::MinMax => "css-fetched-minmax-document",
            BoxesScene::AutoMargins => "css-fetched-auto-margins-document",
        },
        &reference,
        size,
        expected,
    );
    crate::compositor_probe::render_fetched_compositor(
        &tape,
        &[],
        &reference,
        match scene {
            BoxesScene::Ua => crate::compositor_probe::FetchedFrame::Ua,
            BoxesScene::Plain => crate::compositor_probe::FetchedFrame::Boxes,
            BoxesScene::Borders => crate::compositor_probe::FetchedFrame::Borders,
            BoxesScene::Margins => crate::compositor_probe::FetchedFrame::Margins,
            BoxesScene::Sizing => crate::compositor_probe::FetchedFrame::Sizing,
            BoxesScene::MinMax => crate::compositor_probe::FetchedFrame::MinMax,
            BoxesScene::AutoMargins => crate::compositor_probe::FetchedFrame::AutoMargins,
        },
    )
    .expect("actual variable sized no-font detached frame");
}

pub(crate) fn paint_wrapped_text_flow(
    border: IntRect,
    content: libweb_css_parser::css::css_pixels::FfiCssPixelPoint,
    fragments: &[crate::layout::line_records::FragmentRecord],
    border_color: u32,
    background: u32,
    foreground: u32,
) {
    use crate::layout::{glyph_emission::emission_of_glyphs, glyph_payload::CommandPayloadBuilder};
    use libweb_css_parser::css::css_pixels::CssPixelRect;
    let mut builder = DisplayListBuilder::new();
    let color = |argb: u32| {
        let [a, r, g, b] = argb.to_be_bytes();
        Color::from_rgba(r, g, b, a)
    };
    let fill = |rect, color| FillRect {
        rect,
        color,
        compositing_and_blending_operator: CompositingAndBlendingOperator::Normal,
        background_color_animation_effect: EffectNodeIndex::NONE,
    };
    for (r, c) in [
        (IntRect::new(0, 0, 127, 61), Color::from_rgb(255, 255, 255)),
        (
            IntRect::new(border.x, border.y, border.width, 1),
            color(border_color),
        ),
        (
            IntRect::new(border.x, border.y + 1, border.width, border.height - 1),
            color(background),
        ),
    ] {
        builder.append(&fill(r, c), &[], ContextRef::default());
    }
    let font = &fragments[0].glyph_run.as_ref().unwrap().font;
    for fragment in fragments {
        let run = fragment.glyph_run.as_ref().unwrap();
        assert_eq!(run.font.id(), font.id());
        let (x, y) = fragment.offset();
        let (w, h) = fragment.size();
        let absolute = CssPixelRect::new(content.x + x, content.y + y, w, h);
        let device = IntRect::new(
            absolute.x.to_int(),
            absolute.y.to_int(),
            w.to_float().ceil() as i32,
            h.to_float().ceil() as i32,
        );
        let emission = emission_of_glyphs(
            run.bounding_box,
            fragment.baseline,
            fragment.writing_mode,
            absolute,
            device,
            1.0,
        );
        let mut payload = CommandPayloadBuilder::new::<DrawGlyphRun>(&builder);
        let glyphs =
            payload.append_objects(run.glyphs.placed().filter(|g| g.glyph.should_paint()).map(
                |g| DisplayListGlyph {
                    position: FloatPoint { x: g.x, y: g.y },
                    glyph_id: u32::from(g.glyph.glyph_id),
                },
            ));
        builder.append(
            &DrawGlyphRun {
                stroke_width: 0.0,
                font_id: FontResourceId(font.id().0),
                glyphs,
                rect: device,
                glyph_bounding_rect: emission.glyph_bounding_rect,
                translation: emission.baseline_start,
                scale: 1.0,
                horizontal_scale: run.horizontal_scale,
                color: color(foreground),
                orientation: emission.orientation,
                font_smoothing: FontSmoothing::Auto,
            },
            payload.inline_data(),
            ContextRef::default(),
        );
    }
    let tape = builder.finish();
    let mut pixels = vec![0xdeadbeef; 131 * 61];
    // SAFETY: exclusive live pixel span and matching real local font.
    assert!(unsafe { render_tape(&tape, pixels.as_mut_ptr(), pixels.len(), Some(font)) });
    let mut coverage = [0; 2];
    for y in 0..61 {
        for x in 0..127 {
            let actual = pixels[y * 131 + x].to_le_bytes();
            let expected = if (8..92).contains(&x) && y == 4 {
                [18, 52, 86, 255]
            } else if (8..92).contains(&x) && (5..55).contains(&y) {
                [171, 205, 239, 255]
            } else {
                [255; 4]
            };
            if actual != expected {
                assert_eq!(expected, [171, 205, 239, 255]);
                let line = if (12..62).contains(&x) && (8..27).contains(&y) {
                    0
                } else if (12..62).contains(&x) && (32..51).contains(&y) {
                    1
                } else {
                    panic!("unexpected wrapped glyph pixel {x},{y} {actual:?}");
                };
                assert!(
                    actual[0] >= 18
                        && actual[0] <= 171
                        && actual[1] >= 52
                        && actual[1] <= 205
                        && actual[2] >= 86
                        && actual[2] <= 239
                        && actual[3] == 255
                );
                coverage[line] += 1;
            }
        }
        assert!(
            pixels[y * 131 + 127..(y + 1) * 131]
                .iter()
                .all(|&v| v == 0xdeadbeef)
        );
    }
    assert!(coverage.iter().all(|&n| n > 85));
    emit_guest_png("css-wrapped-text-flow", &pixels, |x, y| {
        pixels[y * 131 + x].to_le_bytes()
    });
    println!(
        "r9 actual wrapped text flow: upstream break opportunities, retained fragments and native replay ok"
    );
}
