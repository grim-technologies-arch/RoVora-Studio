//! Frame times for the driver build, one line a second on stderr.

use std::{sync::Mutex, time::Instant};

use gpui_kit::*;

static FRAMES: Mutex<(Option<Instant>, Vec<f32>)> = Mutex::new((None, vec![]));

/// Sits last in the window, so its paint marks the end of a frame that began at `began`.
pub fn meter(began: Instant) -> impl IntoElement {
    canvas(|_, _, _| (), move |_, _, _, _| {
        let Ok(mut frames) = FRAMES.lock() else { return };
        let since = *frames.0.get_or_insert(began);
        frames.1.push(began.elapsed().as_secs_f32() * 1000.0);
        let passed = since.elapsed().as_secs_f32();
        if passed < 1.0 {
            return;
        }
        let mut times = std::mem::take(&mut frames.1);
        times.sort_by(f32::total_cmp);
        let mean = times.iter().sum::<f32>() / times.len() as f32;
        eprintln!("frames: {:.0} per second, building one takes {mean:.1} ms, 99% {:.1} ms, longest {:.1} ms", times.len() as f32 / passed, times[times.len() * 99 / 100], times[times.len() - 1]);
        frames.0 = None;
    })
    .absolute()
    .size_0()
}

/// `ROVORA_PRETEND_BUSY` makes an opened chat look as if its agent works, for timing long chats.
pub fn pretend_busy() -> bool {
    std::env::var_os("ROVORA_PRETEND_BUSY").is_some()
}
