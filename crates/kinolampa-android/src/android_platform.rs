use android_activity::input::{InputEvent, KeyAction, Keycode, MotionAction};
use android_activity::{AndroidApp, InputStatus, MainEvent, PollEvent};
use ndk::hardware_buffer_format::HardwareBufferFormat;
use ndk::native_window::NativeWindow;
use slint::platform::software_renderer::{
    MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
};
use slint::platform::{Key, Platform, PlatformError, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{LogicalPosition, PhysicalSize};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct EventProxy {
    wake_tx: Arc<Mutex<Vec<Box<dyn FnOnce() + Send>>>>,
    waker: android_activity::AndroidAppWaker,
}

impl slint::platform::EventLoopProxy for EventProxy {
    fn quit_event_loop(&self) -> Result<(), slint::EventLoopError> {
        Ok(())
    }

    fn invoke_from_event_loop(
        &self,
        event: Box<dyn FnOnce() + Send>,
    ) -> Result<(), slint::EventLoopError> {
        self.wake_tx.lock().unwrap().push(event);
        self.waker.wake();
        Ok(())
    }
}

pub struct AndroidSoftwarePlatform {
    app: AndroidApp,
    window: Rc<MinimalSoftwareWindow>,
    start_time: Instant,
    wake_queue: Arc<Mutex<Vec<Box<dyn FnOnce() + Send>>>>,
}

impl AndroidSoftwarePlatform {
    pub fn new(app: AndroidApp) -> Self {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        Self {
            app,
            window,
            start_time: Instant::now(),
            wake_queue: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

fn map_keycode(kc: Keycode) -> Option<char> {
    match kc {
        Keycode::DpadUp => Some(Key::UpArrow.into()),
        Keycode::DpadDown => Some(Key::DownArrow.into()),
        Keycode::DpadLeft => Some(Key::LeftArrow.into()),
        Keycode::DpadRight => Some(Key::RightArrow.into()),
        Keycode::DpadCenter | Keycode::Enter | Keycode::NumpadEnter => Some(Key::Return.into()),
        Keycode::Back | Keycode::Escape => Some(Key::Escape.into()),
        Keycode::Del => Some(Key::Backspace.into()),
        Keycode::Space => Some(' '),
        _ => None,
    }
}

fn render_to_native_window(win: &Rc<MinimalSoftwareWindow>, nw: &NativeWindow) {
    let w = nw.width();
    let h = nw.height();
    if w <= 0 || h <= 0 {
        return;
    }

    let win_size = win.size();
    if win_size.width == 0 || win_size.height == 0 {
        return;
    }

    win.draw_if_needed(|renderer| {
        match nw.lock(None) {
            Ok(mut guard) => {
                let stride = guard.stride();
                let buf_w = guard.width().max(0) as usize;
                let buf_h = guard.height().max(0) as usize;
                let fmt = guard.format();
                let ptr = guard.bits();
                let req_w = win_size.width as usize;
                let req_h = win_size.height as usize;
                if ptr.is_null() || stride == 0 || buf_w == 0 || buf_h == 0 {
                    log::warn!("NativeWindow lock returned invalid buffer: ptr={ptr:?} stride={stride} {}x{}", buf_w, buf_h);
                    return;
                }
                if stride < req_w || buf_h < req_h {
                    log::warn!("Buffer size {}x{} (stride {}) < window {}x{}, resyncing", buf_w, buf_h, stride, req_w, req_h);
                    win.set_size(PhysicalSize::new(buf_w as u32, buf_h as u32));
                    win.request_redraw();
                    return;
                }
                if fmt == HardwareBufferFormat::R5G6B5_UNORM {
                    let pixels = unsafe {
                        std::slice::from_raw_parts_mut(
                            ptr as *mut slint::platform::software_renderer::Rgb565Pixel,
                            stride * buf_h,
                        )
                    };
                    renderer.render(pixels, stride);
                } else {
                    let pixels = unsafe {
                        std::slice::from_raw_parts_mut(
                            ptr as *mut PremultipliedRgbaColor,
                            stride * buf_h,
                        )
                    };
                    renderer.render(pixels, stride);
                }
            }
            Err(e) => {
                log::error!("NativeWindow lock failed: {e:?}");
            }
        }
    });
}

impl Platform for AndroidSoftwarePlatform {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(self.window.clone())
    }

    fn duration_since_start(&self) -> Duration {
        self.start_time.elapsed()
    }

    fn new_event_loop_proxy(&self) -> Option<Box<dyn slint::platform::EventLoopProxy>> {
        Some(Box::new(EventProxy {
            wake_tx: Arc::clone(&self.wake_queue),
            waker: self.app.create_waker(),
        }))
    }

    fn run_event_loop(&self) -> Result<(), PlatformError> {
        let mut quit = false;
        let native_win: RefCell<Option<NativeWindow>> = RefCell::new(None);
        let compute_scale = || -> f32 {
            let cfg = self.app.config();
            if cfg.ui_mode_type() == ndk::configuration::UiModeType::Television {
                return 1.5;
            }
            match cfg.density() {
                Some(dpi) if dpi > 0 => (dpi as f32 / 160.0).clamp(1.75, 4.0),
                _ => 2.75,
            }
        };
        let mut scale = compute_scale();
        log::info!("Initial Android scale_factor={scale}, ui_mode={:?}, density={:?}", self.app.config().ui_mode_type(), self.app.config().density());

        while !quit {
            // Drain invoked closures
            {
                let mut q = self.wake_queue.lock().unwrap();
                let items: Vec<_> = q.drain(..).collect();
                drop(q);
                let had_items = !items.is_empty();
                for f in items {
                    f();
                }
                if had_items {
                    self.window.request_redraw();
                }
            }

            slint::platform::update_timers_and_animations();

            if let Some(ref nw) = *native_win.borrow() {
                render_to_native_window(&self.window, nw);
            }

            let timeout = slint::platform::duration_until_next_timer_update()
                .map(|d| d.min(Duration::from_millis(16)))
                .or(Some(Duration::from_millis(16)));

            self.app.poll_events(timeout, |event| match event {
                PollEvent::Main(main_ev) => match main_ev {
                    MainEvent::InitWindow { .. } => {
                        if let Some(nw) = self.app.native_window() {
                            let w = nw.width().max(1);
                            let h = nw.height().max(1);
                            scale = compute_scale();
                            log::info!("InitWindow: {}x{}, scale={}, fmt={:?}", w, h, scale, nw.format());
                            let _ = nw.set_buffers_geometry(w, h, Some(HardwareBufferFormat::R8G8B8A8_UNORM));
                            self.window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale });
                            self.window.set_size(PhysicalSize::new(w as u32, h as u32));
                            self.window.request_redraw();
                            *native_win.borrow_mut() = Some(nw);
                        }
                    }
                    MainEvent::TerminateWindow { .. } => {
                        *native_win.borrow_mut() = None;
                    }
                    MainEvent::WindowResized { .. } | MainEvent::ConfigChanged { .. } => {
                        if let Some(nw) = self.app.native_window() {
                            let w = nw.width().max(1);
                            let h = nw.height().max(1);
                            let _ = nw.set_buffers_geometry(w, h, Some(HardwareBufferFormat::R8G8B8A8_UNORM));
                            let new_scale = compute_scale();
                            if (new_scale - scale).abs() > 0.01 {
                                scale = new_scale;
                                self.window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: scale });
                            }
                            self.window.set_size(PhysicalSize::new(w as u32, h as u32));
                            self.window.request_redraw();
                            *native_win.borrow_mut() = Some(nw);
                        } else if let Some(ref nw) = *native_win.borrow() {
                            let w = nw.width().max(1);
                            let h = nw.height().max(1);
                            let _ = nw.set_buffers_geometry(w, h, Some(HardwareBufferFormat::R8G8B8A8_UNORM));
                            self.window.set_size(PhysicalSize::new(w as u32, h as u32));
                            self.window.request_redraw();
                        }
                    }
                    MainEvent::InputAvailable => {
                        if let Ok(mut iter) = self.app.input_events_iter() {
                            loop {
                                let read_any = iter.next(|ev| match ev {
                                    InputEvent::KeyEvent(kev) => {
                                        log::info!("KeyEvent: {:?} action={:?}", kev.key_code(), kev.action());
                                        if let Some(ch) = map_keycode(kev.key_code()) {
                                            let text = slint::SharedString::from(ch);
                                            match kev.action() {
                                                KeyAction::Down => {
                                                    self.window.dispatch_event(WindowEvent::KeyPressed { text });
                                                    self.window.request_redraw();
                                                }
                                                KeyAction::Up => {
                                                    self.window.dispatch_event(WindowEvent::KeyReleased { text });
                                                    self.window.request_redraw();
                                                }
                                                _ => {}
                                            }
                                            InputStatus::Handled
                                        } else {
                                            InputStatus::Unhandled
                                        }
                                    }
                                    InputEvent::MotionEvent(mev) => {
                                        if let Some(p) = mev.pointers().next() {
                                            let pos = LogicalPosition::new(p.x() / scale, p.y() / scale);
                                            match mev.action() {
                                                MotionAction::Down => {
                                                    self.window.dispatch_event(WindowEvent::PointerPressed {
                                                        position: pos,
                                                        button: PointerEventButton::Left,
                                                    });
                                                    self.window.request_redraw();
                                                }
                                                MotionAction::Move => {
                                                    self.window.dispatch_event(WindowEvent::PointerMoved {
                                                        position: pos,
                                                    });
                                                    self.window.request_redraw();
                                                }
                                                MotionAction::Up | MotionAction::Cancel => {
                                                    self.window.dispatch_event(WindowEvent::PointerReleased {
                                                        position: pos,
                                                        button: PointerEventButton::Left,
                                                    });
                                                    self.window.request_redraw();
                                                }
                                                _ => {}
                                            }
                                        }
                                        InputStatus::Handled
                                    }
                                    _ => InputStatus::Unhandled,
                                });
                                if !read_any {
                                    break;
                                }
                            }
                        }
                    }
                    MainEvent::Destroy => {
                        quit = true;
                    }
                    _ => {}
                },
                _ => {}
            });
        }
        Ok(())
    }
}
