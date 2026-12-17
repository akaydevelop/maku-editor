use super::{FilmcraftApp, FrameKey, GpuState, frames, gpu_compositor_unsupported, plan_side};

impl FilmcraftApp {
    /// Enable the GPU compositor on the eframe wgpu device.
    pub fn set_wgpu(&mut self, rs: eframe::egui_wgpu::RenderState) {
        if let Some(why) = gpu_compositor_unsupported(&rs.adapter) {
            log::warn!("GPU compositor disabled ({why}); compositing on the CPU");
            // Say so instead of letting the preview quietly crawl: "GPU 0 %, CPU 100 %" with no
            // explanation read like a renderer bug when the machine simply has no GPU access.
            self.ui.status = format!("{} ({why})", tl!("GPU acceleration is unavailable; preview renders on the CPU"));
            return;
        }
        // wgpu's default reaction to a validation or internal error, or a lost device, is to panic,
        // which closed the app (or left the monitors blank) on GPUs the compositor doesn't suit. Log
        // instead and fall back to the CPU compositor. The effect stage captures its own errors, so
        // a failure there only sends effects to the CPU.
        let broken = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let flag = broken.clone();
        rs.device.on_uncaptured_error(std::sync::Arc::new(move |e: eframe::wgpu::Error| {
            log::error!("GPU error, switching to the CPU compositor: {e}");
            flag.store(true, std::sync::atomic::Ordering::Relaxed);
        }));
        // Mod: building the compositor compiles its shaders, about four seconds at every start on Windows: on the desktop a thread
        // of its own builds it while the window opens, and `install_ready_gpu` takes it over once it is done.
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (device, queue) = (rs.device.clone(), rs.queue.clone());
            let (tx, rx) = std::sync::mpsc::channel();
            let spawned = std::thread::Builder::new().name("gpu-compositor-init".into()).spawn(move || {
                let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| filmcraft_gpu::GpuCompositor::new(&device, &queue)));
                // The app may have closed meanwhile: nobody is left to take it.
                let _ = tx.send(made.ok());
            });
            match spawned {
                Ok(_) => self.gpu_pending = Some(PendingGpu { render_state: rs, broken, made: rx }),
                Err(error) => log::error!("GPU compositor could not start ({error}); compositing on the CPU"),
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| filmcraft_gpu::GpuCompositor::new(&rs.device, &rs.queue)));
            self.install_gpu(rs, broken, made.ok());
        }
    }

    /// Mod: take over the GPU compositor once its thread has built it; until then the monitors composite on the CPU.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn install_ready_gpu(&mut self) {
        let Some(pending) = &self.gpu_pending else { return };
        let made = match pending.made.try_recv() {
            Ok(made) => made,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => None,
        };
        let Some(PendingGpu { render_state, broken, .. }) = self.gpu_pending.take() else { return };
        self.install_gpu(render_state, broken, made);
    }

    fn install_gpu(
        &mut self,
        rs: eframe::egui_wgpu::RenderState,
        broken: std::sync::Arc<std::sync::atomic::AtomicBool>,
        made: Option<filmcraft_gpu::GpuCompositor>,
    ) {
        match made {
            Some(compositor) if !broken.load(std::sync::atomic::Ordering::Relaxed) => {
                let max_texture = rs.device.limits().max_texture_dimension_2d;
                self.frames.set_raw_16bit(compositor.uploads_raw_16bit());
                self.gpu = Some(GpuState {
                    render_state: rs,
                    compositor,
                    texture: None,
                    last_key: None,
                    pending_picture: None,
                    size: (0, 0),
                    last_ms: 0.0,
                    broken,
                    max_texture,
                    resident_nv12: None,
                });
            }
            _ => log::error!("GPU compositor failed to initialise; compositing on the CPU"),
        }
    }

    /// The desktop's hardware decoder can publish NV12 on the monitor's device.
    pub fn set_resident_nv12(&mut self, enabled: std::sync::Arc<std::sync::atomic::AtomicBool>) {
        if let Some(gpu) = &mut self.gpu {
            gpu.resident_nv12 = Some(enabled);
        }
    }

    /// Drop the GPU compositor after a GPU error; the monitors composite on the CPU from then on.
    fn disable_gpu(&mut self, why: &str) {
        log::error!("GPU compositor disabled: {why}");
        self.frames.set_raw_16bit(false);
        if let Some(g) = self.gpu.take()
            && let Some(id) = g.texture
        {
            g.render_state.renderer.write().free_texture(&id);
        }
        self.ui.status = tl!("Graphics problem: switched to software compositing").into();
    }

    /// Keep the registered texture available to layout while the input pass runs.
    pub(crate) fn present_program_picture(
        &mut self,
        ctx: &egui::Context,
        key: FrameKey,
        plan: std::sync::Arc<frames::GpuPlan>,
        playing: bool,
    ) -> (Option<egui::TextureId>, Option<FrameKey>) {
        if super::input_before_render(ctx, playing)
            && let Some(g) = self.gpu.as_mut()
            && let Some(id) = g.texture
            && g.last_key != Some(key)
        {
            g.pending_picture = Some((key, plan));
            return (Some(id), Some(key));
        }
        if let Some(g) = self.gpu.as_mut() {
            g.pending_picture = None;
        }
        self.gpu_present(key, &plan).map_or((None, None), |(id, _)| (Some(id), Some(key)))
    }

    pub(super) fn finish_program_picture(&mut self) {
        if let Some((key, plan)) = self.gpu.as_mut().and_then(|g| g.pending_picture.take()) {
            self.gpu_present(key, &plan);
        }
    }

    /// Composite a plan on the GPU and return the egui texture showing it.
    pub fn gpu_present(&mut self, key: FrameKey, plan: &frames::GpuPlan) -> Option<(egui::TextureId, (u32, u32))> {
        if self.gpu.as_ref()?.broken.load(std::sync::atomic::Ordering::Relaxed) {
            self.disable_gpu("device error");
            return None;
        }
        let g = self.gpu.as_mut()?;
        if g.last_key == Some(key)
            && let Some(t) = g.texture
        {
            return Some((t, g.size));
        }
        if plan_side(&plan.plan) > g.max_texture as usize {
            self.disable_gpu("frame larger than the GPU's maximum texture size");
            return None;
        }
        let t0 = web_time::Instant::now();
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (view, size) = g.compositor.composite_prepared(&plan.plan, Some(&plan.prepared));
            (view.clone(), size)
        }));
        let Ok((view, size)) = ran else {
            self.disable_gpu("compositor panicked");
            return None;
        };
        let g = self.gpu.as_mut()?;
        g.last_ms = t0.elapsed().as_secs_f32() * 1000.0;
        let mut renderer = g.render_state.renderer.write();
        let id = match g.texture {
            Some(id) => {
                renderer.update_egui_texture_from_wgpu_texture(&g.render_state.device, &view, eframe::wgpu::FilterMode::Linear, id);
                id
            }
            None => renderer.register_native_texture(&g.render_state.device, &view, eframe::wgpu::FilterMode::Linear),
        };
        g.texture = Some(id);
        g.last_key = Some(key);
        g.size = size;
        Some((id, size))
    }
}

/// Mod: a GPU compositor whose shaders are still compiling on their own thread.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct PendingGpu {
    render_state: eframe::egui_wgpu::RenderState,
    broken: std::sync::Arc<std::sync::atomic::AtomicBool>,
    /// The built compositor, or `None` when building it panicked.
    made: std::sync::mpsc::Receiver<Option<filmcraft_gpu::GpuCompositor>>,
}
