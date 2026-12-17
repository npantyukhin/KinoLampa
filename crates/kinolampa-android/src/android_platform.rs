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

    win.draw_if_needed(|renderer| {
        match nw.lock(None) {
            Ok(mut guard) => {
                let stride = guard.stride();
                let height = guard.height();
                let fmt = guard.format();
                let ptr = guard.bits();
                log::info!("Rendering frame: {}x{} stride={} fmt={:?}", nw.width(), height, stride, fmt);
                if ptr.is_null() || stride == 0 || height == 0 {
                    log::warn!("NativeWindow lock returned invalid buffer: ptr={ptr:?} stride={stride} height={height}");
                    return;
                }
                if fmt == HardwareBufferFormat::R5G6B5_UNORM {
                    let pixels = unsafe {
                        std::slice::from_raw_parts_mut(
                            ptr as *mut slint::platform::software_renderer::Rgb565Pixel,
                            stride * height,
                        )
                    };
                    renderer.render(pixels, stride);
                } else {
                    let pixels = unsafe {
                        std::slice::from_raw_parts_mut(
                            ptr as *mut PremultipliedRgbaColor,
                            stride * height,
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
        let scale = 1.5f32;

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
                            log::info!("InitWindow: {}x{}, fmt={:?}", w, h, nw.format());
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
                    MainEvent::WindowResized { .. } => {
                        if let Some(ref nw) = *native_win.borrow() {
                            let w = nw.width().max(1) as u32;
                            let h = nw.height().max(1) as u32;
                            self.window.set_size(PhysicalSize::new(w, h));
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
                                                }
                                                MotionAction::Move => {
                                                    self.window.dispatch_event(WindowEvent::PointerMoved {
                                                        position: pos,
                                                    });
                                                }
                                                MotionAction::Up | MotionAction::Cancel => {
                                                    self.window.dispatch_event(WindowEvent::PointerReleased {
                                                        position: pos,
                                                        button: PointerEventButton::Left,
                                                    });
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
