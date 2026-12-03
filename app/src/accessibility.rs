use crate::{AppWindow, Theme};
use slint::ComponentHandle;
use slint::winit_030::winit::event::{Ime, WindowEvent};

pub(crate) fn window_event(ui: &AppWindow, event: &WindowEvent) {
    let theme = ui.global::<Theme>();
    match event {
        WindowEvent::Ime(Ime::Preedit(text, _)) => theme.set_ime_composing(!text.is_empty()),
        WindowEvent::Ime(Ime::Commit(_) | Ime::Disabled) => theme.set_ime_composing(false),
        WindowEvent::Focused(false) => theme.set_ime_composing(false),
        WindowEvent::Focused(true) | WindowEvent::ThemeChanged(_) => refresh_palette(ui),
        _ => {}
    }
}

#[cfg(windows)]
pub(crate) fn refresh_palette(ui: &AppWindow) {
    use std::ffi::c_void;
    use std::mem::size_of;

    use slint::Color;
    use windows_sys::Win32::Graphics::Gdi::{
        COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_WINDOW, COLOR_WINDOWTEXT, GetSysColor,
    };
    use windows_sys::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SystemParametersInfoW};

    let size = size_of::<HIGHCONTRASTW>() as u32;
    let mut contrast = HIGHCONTRASTW {
        cbSize: size,
        ..Default::default()
    };
    // The structure and the output pointer remain valid through the system query.
    let active = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            size,
            (&mut contrast as *mut HIGHCONTRASTW).cast::<c_void>(),
            0,
        ) != 0
            && contrast.dwFlags & HCF_HIGHCONTRASTON != 0
    };
    let theme = ui.global::<Theme>();
    if active {
        let color = |index| {
            let [r, g, b, _] = unsafe { GetSysColor(index) }.to_le_bytes();
            Color::from_rgb_u8(r, g, b)
        };
        let surface = color(COLOR_WINDOW);
        let luminance = 2126 * u32::from(surface.red())
            + 7152 * u32::from(surface.green())
            + 722 * u32::from(surface.blue());
        theme.set_contrast_surface(surface);
        theme.set_contrast_text(color(COLOR_WINDOWTEXT));
        theme.set_contrast_selection(color(COLOR_HIGHLIGHT));
        theme.set_contrast_selection_text(color(COLOR_HIGHLIGHTTEXT));
        theme.set_contrast_dark(luminance < 1_280_000);
    }
    theme.set_high_contrast(active);
    theme.invoke_sync_widget_palette();
}

#[cfg(not(windows))]
pub(crate) fn refresh_palette(_ui: &AppWindow) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::AssistantCommand;
    use i_slint_backend_testing::{TestingBackend, TestingBackendOptions, mock_elapsed_time};
    use slint::platform::{Key, WindowEvent as SlintEvent};
    use slint::{Color, LogicalSize, PhysicalSize};
    use std::time::Duration;

    #[test]
    fn composition_defers_shortcuts_and_high_contrast_fits_at_150_percent() {
        let _ =
            slint::platform::set_platform(Box::new(TestingBackend::new(TestingBackendOptions {
                mock_time: true,
                threading: false,
                renderer_name: Some("software".into()),
            })));
        let ui = AppWindow::new().unwrap();
        crate::init(&ui, 1);
        ui.show().unwrap();
        ui.window()
            .dispatch_event(SlintEvent::ScaleFactorChanged { scale_factor: 1.5 });
        // The testing adapter always converts set_size() at scale 1, so send both sizes explicitly.
        ui.window().set_size(PhysicalSize::new(1536, 960));
        ui.window().dispatch_event(SlintEvent::Resized {
            size: LogicalSize::new(1024.0, 640.0),
        });
        assert_eq!(ui.window().scale_factor(), 1.5);
        ui.set_page(3);
        let contrast = ui.global::<Theme>();
        let foreground = Color::from_rgb_u8(255, 255, 128);
        contrast.set_contrast_surface(Color::from_rgb_u8(0, 0, 0));
        contrast.set_contrast_text(foreground);
        contrast.set_contrast_dark(true);
        contrast.set_high_contrast(true);
        contrast.invoke_sync_widget_palette();
        assert_eq!(contrast.get_text(), foreground);
        assert_eq!(contrast.get_focus(), foreground);
        mock_elapsed_time(Duration::from_millis(400));
        let frame = ui.window().take_snapshot().unwrap();
        assert_eq!((frame.width(), frame.height()), (1536, 960));
        assert!(ui.get_layout_min_width() <= 1024.0 && ui.get_layout_min_height() <= 640.0);
        save(&frame, "en-1536x960-high-contrast.png");

        let weak = ui.as_weak();
        ui.on_assistant_action(move |command, _, _| {
            if command == AssistantCommand::Close
                && let Some(ui) = weak.upgrade()
            {
                ui.set_assistant_open(false);
            }
        });
        ui.set_assistant_open(true);
        window_event(
            &ui,
            &WindowEvent::Ime(Ime::Preedit("한".into(), Some((0, 3)))),
        );
        let escape = || {
            ui.window().dispatch_event(SlintEvent::KeyPressed {
                text: Key::Escape.into(),
            });
            ui.window().dispatch_event(SlintEvent::KeyReleased {
                text: Key::Escape.into(),
            });
        };
        escape();
        assert!(ui.get_assistant_open() && contrast.get_ime_composing());
        window_event(&ui, &WindowEvent::Ime(Ime::Commit("한".into())));
        escape();
        assert!(!ui.get_assistant_open() && !contrast.get_ime_composing());
        ui.hide().unwrap();

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("contrast.auler");
        let input = auler_domain::input::InputDocument::from_json(include_str!(
            "../../samples/reference.json"
        ))
        .unwrap();
        let data = auler_domain::resolve::resolve(&input).unwrap();
        let term = data.setup.key;
        {
            use auler_store::{ChangeMeta, Workspace};
            let workspace = Workspace::create(&path, "Synthetic department").unwrap();
            workspace
                .import_term(data, ChangeMeta::direct("Synthetic contrast fixture"))
                .unwrap();
            let mut draft = auler_domain::input::InputDocument::new(term.year, term.season.code());
            let mut course = input.courses[0].clone();
            course.name = "Proposed course name".into();
            draft.courses.push(course);
            workspace
                .create_review(term, draft, ChangeMeta::direct("Update course name"))
                .unwrap();
        }
        let live = AppWindow::new().unwrap();
        crate::workspace::init(&live, 1, Some(&path));
        live.window().set_size(LogicalSize::new(1024.0, 640.0));
        live.show().unwrap();
        let theme = live.global::<Theme>();
        theme.set_contrast_text(foreground);
        theme.set_contrast_dark(true);
        theme.set_high_contrast(true);
        theme.invoke_sync_widget_palette();
        live.set_page(4);
        live.invoke_review_queue_action(1, 0);
        mock_elapsed_time(Duration::from_millis(400));
        save(
            &live.window().take_snapshot().unwrap(),
            "en-1024x640-high-contrast-review-selected.png",
        );
        live.hide().unwrap();
    }

    fn save(frame: &slint::SharedPixelBuffer<slint::Rgba8Pixel>, name: &str) {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/tmp/ui-snapshots");
        std::fs::create_dir_all(&root).unwrap();
        let mut encoder = png::Encoder::new(
            std::fs::File::create(root.join(name)).unwrap(),
            frame.width(),
            frame.height(),
        );
        encoder.set_color(png::ColorType::Rgba);
        encoder
            .write_header()
            .unwrap()
            .write_image_data(frame.as_bytes())
            .unwrap();
    }
}
