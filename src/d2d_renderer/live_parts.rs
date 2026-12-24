//! Small animated parts (spectrum icons, playback progress) redrawn on their own while the rest
//! of the window stands still.
//!
//! A full frame leaves these parts out, copies the pixels below them, then draws them on top.
//! Following ticks put those pixels back and draw only the parts, so nothing else is rebuilt.
use super::*;

struct LiveBars {
    rect: RectF,
    color: Color,
    symmetric: bool,
}

struct LivePatch {
    px: DirtyRectPx,
    below: ID2D1Bitmap1,
}

#[derive(Default)]
pub(in crate::d2d_renderer) struct LiveParts {
    collecting: bool,
    /// Where nothing is painted over a part later in the same frame.
    zones: Vec<RectF>,
    /// Active `push_clip` rectangles.
    clips: std::cell::RefCell<Vec<RectF>>,
    bars: std::cell::RefCell<Vec<LiveBars>>,
    /// A spectrum icon had to be drawn in place.
    blocked: Cell<bool>,
    patches: Vec<LivePatch>,
    ready: bool,
    /// Swapchain buffers that still hold an older frame.
    stale_buffers: u32,
}

impl LiveParts {
    /// A new full or partial frame begins; whatever was collected no longer applies.
    pub(in crate::d2d_renderer) fn reset(&mut self) {
        self.collecting = false;
        self.ready = false;
        self.blocked.set(false);
        self.clips.borrow_mut().clear();
        self.bars.borrow_mut().clear();
    }

    pub(in crate::d2d_renderer) fn frame_presented(&mut self, buffers: u32) {
        self.stale_buffers = buffers.saturating_sub(1);
    }

    pub(in crate::d2d_renderer) fn push_clip(&self, r: RectF) {
        if self.collecting {
            self.clips.borrow_mut().push(r);
        }
    }

    pub(in crate::d2d_renderer) fn pop_clip(&self) {
        if self.collecting {
            self.clips.borrow_mut().pop();
        }
    }

    /// Takes a spectrum icon out of the frame. `false` means the caller draws it in place.
    pub(in crate::d2d_renderer) fn defer_bars(
        &self,
        rect: RectF,
        color: Color,
        symmetric: bool,
    ) -> bool {
        if !self.collecting {
            return false;
        }
        let holds = |o: &RectF| {
            rect.x >= o.x && rect.y >= o.y && rect.right() <= o.right() && rect.bottom() <= o.bottom()
        };
        let fits = self.zones.iter().any(holds) && self.clips.borrow().iter().all(holds);
        if fits {
            self.bars.borrow_mut().push(LiveBars {
                rect,
                color,
                symmetric,
            });
        } else {
            self.blocked.set(true);
        }
        fits
    }
}

impl D2DRenderer {
    /// Call right after `begin_draw_dirty` on a full frame.
    pub fn begin_live_collect(&mut self, zones: Vec<RectF>) {
        self.live.zones = zones;
        // Only the flip-model chain keeps its presented frame readable.
        self.live.collecting =
            self.swap_buffer_count == 3 && self.dirty_state.borrow().active_dirty_clip_px.is_none();
    }

    pub fn live_collecting(&self) -> bool {
        self.live.collecting
    }

    /// Whether the last frame can be continued with `begin_live_tick`.
    pub fn live_ready(&self) -> bool {
        self.live.ready && self.has_presented_frame && self.backbuffer_rotated_after_present.get()
    }

    /// Copies the pixels below the collected parts and `extra`. Draw the parts afterwards.
    pub fn finish_live_collect(&mut self, extra: Option<RectF>) {
        if !std::mem::take(&mut self.live.collecting) {
            return;
        }
        let rects: Vec<RectF> = self
            .live
            .bars
            .borrow()
            .iter()
            .map(|b| b.rect.inset(-2.0, -2.0))
            .chain(extra)
            .collect();
        let s = self.dpi_scale.max(0.1);
        let (w, h) = (self.width_px, self.height_px);
        let areas: Vec<DirtyRectPx> = rects
            .iter()
            .filter_map(|r| {
                DirtyRectPx::new(
                    (r.x * s).floor() as i32,
                    (r.y * s).floor() as i32,
                    (r.right() * s).ceil() as i32,
                    (r.bottom() * s).ceil() as i32,
                )
                .clamp_to_bounds(w, h)
            })
            .collect();
        let Some(target) = self.target_bitmap.clone() else {
            return;
        };
        self.flush_dc();
        let mut old = std::mem::take(&mut self.live.patches);
        for px in &areas {
            let size = D2D_SIZE_U {
                width: (px.right - px.left) as u32,
                height: (px.bottom - px.top) as u32,
            };
            let reuse = old
                .iter()
                .position(|p| unsafe { p.below.GetPixelSize() } == size)
                .map(|i| old.swap_remove(i).below);
            let Some(below) = reuse.or_else(|| self.new_live_bitmap(size)) else {
                return;
            };
            let src = D2D_RECT_U {
                left: px.left as u32,
                top: px.top as u32,
                right: px.right as u32,
                bottom: px.bottom as u32,
            };
            if unsafe { below.CopyFromBitmap(None, &target, Some(&src)) }.is_err() {
                return;
            }
            self.live.patches.push(LivePatch { px: *px, below });
        }
        self.live.ready = !self.live.blocked.get() && !self.live.patches.is_empty();
    }

    fn new_live_bitmap(&self, size: D2D_SIZE_U) -> Option<ID2D1Bitmap1> {
        let props = D2D1_BITMAP_PROPERTIES1 {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: if self.premultiplied_swapchain {
                    D2D1_ALPHA_MODE_PREMULTIPLIED
                } else {
                    D2D1_ALPHA_MODE_IGNORE
                },
            },
            dpiX: 96.0,
            dpiY: 96.0,
            bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
            colorContext: std::mem::ManuallyDrop::new(None),
        };
        unsafe { self.dc.CreateBitmap(size, None, 0, &props) }.ok()
    }

    /// Draws the collected spectrum icons with the current levels.
    pub fn draw_live_bars(&self, levels: &[f32]) {
        for b in self.live.bars.borrow().iter() {
            self.draw_live_equalizer_bars(b.rect, b.color, levels, b.symmetric);
        }
    }

    /// Starts a tick that repaints only the parts. After `true`, draw them and call
    /// `present_live_tick`. After `false`, draw a normal frame.
    pub fn begin_live_tick(&mut self) -> bool {
        if !self.live_ready() {
            return false;
        }
        if self.live.stale_buffers > 0 {
            if self.copy_presented_frame().is_none() {
                self.live.ready = false;
                return false;
            }
            self.live.stale_buffers -= 1;
        }
        self.backbuffer_rotated_after_present.set(false);
        unsafe {
            self.dc.BeginDraw();
            let dpi = 96.0 * self.dpi_scale;
            self.dc.SetDpi(96.0, 96.0);
            self.dc.SetTransform(&Matrix3x2::identity());
            self.dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_COPY);
            for p in &self.live.patches {
                let at = D2D_RECT_F {
                    left: p.px.left as f32,
                    top: p.px.top as f32,
                    right: p.px.right as f32,
                    bottom: p.px.bottom as f32,
                };
                self.dc.DrawBitmap(
                    &p.below,
                    Some(&at),
                    1.0,
                    D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR,
                    None,
                    None,
                );
            }
            self.dc.SetPrimitiveBlend(D2D1_PRIMITIVE_BLEND_SOURCE_OVER);
            self.dc.SetDpi(dpi, dpi);
        }
        true
    }

    /// Brings the current back buffer up to the frame on screen.
    fn copy_presented_frame(&self) -> Option<()> {
        use windows::Win32::Graphics::Direct3D11::ID3D11Resource;
        unsafe {
            let shown: ID3D11Texture2D = self.swap_chain.GetBuffer(self.swap_buffer_count - 1).ok()?;
            let next: ID3D11Texture2D = self.swap_chain.GetBuffer(0).ok()?;
            let device: ID3D11Device = self.dxgi_device.cast().ok()?;
            let (dst, src): (ID3D11Resource, ID3D11Resource) = (next.cast().ok()?, shown.cast().ok()?);
            device.GetImmediateContext().ok()?.CopyResource(&dst, &src);
        }
        Some(())
    }

    pub fn present_live_tick(&mut self) {
        let areas: Vec<DirtyRectPx> = self.live.patches.iter().map(|p| p.px).collect();
        let mut rects: Vec<RECT> = areas
            .iter()
            .map(|r| RECT {
                left: r.left,
                top: r.top,
                right: r.right,
                bottom: r.bottom,
            })
            .collect();
        let shown = unsafe {
            self.dc.EndDraw(None, None).and_then(|_| {
                let params = DXGI_PRESENT_PARAMETERS {
                    DirtyRectsCount: rects.len() as u32,
                    pDirtyRects: if rects.is_empty() {
                        std::ptr::null_mut()
                    } else {
                        rects.as_mut_ptr()
                    },
                    pScrollRect: std::ptr::null_mut(),
                    pScrollOffset: std::ptr::null_mut(),
                };
                self.swap_chain.Present1(0, DXGI_PRESENT(0), &params).ok()
            })
        };
        self.dc_flush_seq.set(self.dc_flush_seq.get().wrapping_add(1));
        if let Err(e) = shown {
            crate::logger::warn("d2d", &format!("live tick error ({e:?}); recreating backbuffer"));
            let _ = self.recreate_backbuffer_target();
            return;
        }
        self.backbuffer_rotated_after_present.set(true);
        self.bump_stat(|st| st.live_ticks += 1);
        let mut ds = self.dirty_state.borrow_mut();
        ds.history_prev2 = std::mem::replace(&mut ds.history_prev1, areas);
    }
}

#[cfg(test)]
impl D2DRenderer {
    /// Blocks until the GPU has finished everything sent so far.
    pub fn wait_for_gpu(&self) {
        use windows::Win32::Graphics::Direct3D11::{D3D11_QUERY_DESC, D3D11_QUERY_EVENT};
        unsafe {
            let device: ID3D11Device = self.dxgi_device.cast().expect("device");
            let ctx = device.GetImmediateContext().expect("context");
            let desc = D3D11_QUERY_DESC {
                Query: D3D11_QUERY_EVENT,
                MiscFlags: 0,
            };
            let mut query = None;
            device.CreateQuery(&desc, Some(&mut query)).expect("query");
            let query = query.expect("query");
            ctx.End(&query);
            ctx.Flush();
            let mut done = 0i32;
            while done == 0 {
                let _ = ctx.GetData(&query, Some((&raw mut done).cast()), 4, 0);
                std::hint::spin_loop();
            }
        }
    }
}
