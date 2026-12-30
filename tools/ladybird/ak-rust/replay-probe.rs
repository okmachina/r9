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
            FillRect, InlineClipKind, ReplayClip, ReplayLayer,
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
    FloatVector3, IntRect, IntSize, WindingRule, image_frame::ImageFrameHandle, path::Path,
};
unsafe extern "C" {
    fn r9_cpu_canvas_new(pixels: *mut u32, count: usize) -> *mut c_void;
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
struct CpuPainter {
    ctx: *mut c_void,
    failed: bool,
    depth: usize,
}
impl CpuPainter {
    fn mark(&mut self, ok: bool) {
        self.failed |= !ok;
    }
    fn reject(&mut self) {
        self.failed = true;
    }
}
impl Drop for CpuPainter {
    fn drop(&mut self) {
        unsafe { r9_cpu_canvas_drop(self.ctx) }
    }
}
impl ReplayPainter for CpuPainter {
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
    fn draw_glyph_run(&mut self, _: &GlyphRunDraw<'_>, _: &Paint<'_, ()>) {
        self.reject();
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
    let Ok(runs) = validate_tape(&tape.bytes, tape.command_runs.as_slice().as_bytes()) else {
        return false;
    };
    if runs.iter().any(|run| run.context != ContextRef::default()) {
        return false;
    }
    let mut accepted = true;
    let mut commands = 0u32;
    for_each_command(&tape.bytes, |header, _, payload| {
        commands += 1;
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
    accepted && (1..=64).contains(&commands)
}

unsafe fn render_rect_tape(tape: &RecordedDisplayList, pixels: *mut u32, count: usize) -> bool {
    if !admit_rect_tape(tape) {
        return false;
    }
    let ctx = unsafe { r9_cpu_canvas_new(pixels, count) };
    if ctx.is_null() {
        return false;
    }
    let mut painter = CpuPainter { ctx, failed: false, depth: 0 };
    painter.mark(unsafe { r9_cpu_canvas_init(ctx) });
    let rect = IntRect::new(0, 0, 127, 61);
    let start = CanvasAtStart {
        matrix: FloatMatrix4x4::identity(),
        clip_bounds: rect,
        shown_rect: rect,
        allows_lcd_text: false,
    };
    let tree = VisualContextTree::create_identity();
    let frame = ReplayFrame::unscrolled(0);
    let records = RecordsContext { tree: &tree, frame: &frame, scrollbar_part: None };
    let mut rasters = RasterCaches::default();
    replay_records(
        &tape.bytes,
        &records,
        &mut ReplayCanvas::new(start, &mut painter, &mut rasters),
    );
    !painter.failed && painter.depth == 0 && unsafe { r9_cpu_canvas_finish(ctx) }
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
    builder.append(&fill(rect, Color::from_rgb(0, 0, 255)), &[], ContextRef::default());
    let clip = PendingInlineClip::intersecting_float_rect(FloatRect::new(7.0, 8.0, 79.0, 37.0));
    builder.append_with_inline_state(
        &fill(IntRect::new(0, 0, 100, 50), Color::from_rgb(255, 0, 0)),
        &[],
        ContextRef::default(),
        &[clip],
        Some(AffineTransform::new(1., 0., 0., 1., 7., 8.)),
    );
    builder.append(
        &fill(IntRect::new(53, 23, 61, 31), Color::from_rgba(0, 255, 0, 128)),
        &[],
        ContextRef::default(),
    );
    unsafe { render_rect_tape(&builder.finish(), pixels, count) }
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
