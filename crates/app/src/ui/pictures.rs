//! Pictures from files, kept at the size they are shown and let go when nobody looks at them.
//!
//! The interface library keeps every decoded file at full size until the app closes, in memory and
//! on the graphics card. With hundreds of pictures and models that is gigabytes.

use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    pin::Pin,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui_kit::*;
use smallvec::smallvec;

/// Pictures nobody has looked at for this long are let go.
const IDLE: Duration = Duration::from_secs(20);
/// Over this many bytes, pictures that just left the screen go too, oldest first.
const ROOM: usize = 96 << 20;
/// Still on screen, or only just off it.
const FRESH: Duration = Duration::from_secs(2);
/// Files decoded at once.
const PARALLEL: usize = 3;

type Key = (PathBuf, u32);

enum State {
    Waiting(Vec<EntityId>),
    Ready(Arc<RenderImage>),
    Failed,
}

struct Kept {
    state: State,
    bytes: usize,
    used: Instant,
}

#[derive(Default)]
struct Pictures {
    kept: HashMap<Key, Kept>,
    line: VecDeque<Key>,
    reading: usize,
    sweeping: bool,
}

impl Global for Pictures {}

/// A picture file, decoded for a box whose longest side is `side`.
pub fn pic(path: impl Into<PathBuf>, side: f32) -> Img {
    let path = path.into();
    img(ImageSource::Custom(Arc::new(move |window: &mut Window, cx: &mut App| {
        // Steps, so that a small change of size does not decode the file again.
        let side = ((side * window.scale_factor() / 128.0).ceil() as u32).clamp(1, 32) * 128;
        look((path.clone(), side), window.current_view(), cx).map(Ok)
    })))
}

/// The file was written again, so what was decoded no longer counts.
pub fn forget(path: &std::path::Path, cx: &mut App) {
    let old: Vec<Key> = cx.default_global::<Pictures>().kept.keys().filter(|k| k.0 == path).cloned().collect();
    old.iter().for_each(|key| release(key, cx));
}

fn look(key: Key, view: EntityId, cx: &mut App) -> Option<Arc<RenderImage>> {
    let pictures = cx.default_global::<Pictures>();
    if let Some(kept) = pictures.kept.get_mut(&key) {
        kept.used = Instant::now();
        return match &mut kept.state {
            State::Ready(picture) => Some(picture.clone()),
            State::Waiting(views) => {
                if !views.contains(&view) {
                    views.push(view);
                }
                None
            }
            State::Failed => None,
        };
    }
    pictures.kept.insert(key.clone(), Kept { state: State::Waiting(vec![view]), bytes: 0, used: Instant::now() });
    pictures.line.push_back(key);
    read_next(cx);
    sweep_later(cx);
    None
}

fn read_next(cx: &mut App) {
    loop {
        let pictures = cx.default_global::<Pictures>();
        if pictures.reading >= PARALLEL {
            return;
        }
        // The newest request is the one on screen while someone scrolls.
        let Some(key) = pictures.line.pop_back() else { return };
        if !pictures.kept.contains_key(&key) {
            continue;
        }
        pictures.reading += 1;
        let (path, side) = key.clone();
        let small = cx.background_executor().spawn(async move { rovora_assets::small(&path, side).ok().map(|mut picture| {
            // The window wants BGRA.
            picture.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
            Arc::new(RenderImage::new(smallvec![image::Frame::new(picture)]))
        }) });
        cx.spawn(async move |cx| {
            let mut picture = small.await;
            if picture.is_none() {
                // Drawings and rarer formats are read by the interface library.
                let other = cx.update(|cx| {
                    let load: Pin<Box<dyn Future<Output = _> + Send>> = Box::pin(<ImageAssetLoader as Asset>::load(Resource::Path(key.0.clone().into()), cx));
                    load
                });
                picture = other.await.ok();
            }
            cx.update(|cx| {
                let pictures = cx.default_global::<Pictures>();
                pictures.reading -= 1;
                if let Some(kept) = pictures.kept.get_mut(&key) {
                    kept.bytes = picture.as_ref().map_or(0, |p| { let s = p.size(0); s.width.0.max(0) as usize * s.height.0.max(0) as usize * 4 * p.frame_count() });
                    let was = std::mem::replace(&mut kept.state, picture.map_or(State::Failed, State::Ready));
                    if let State::Waiting(views) = was {
                        views.into_iter().for_each(|view| cx.notify(view));
                    }
                }
                read_next(cx);
            });
        })
        .detach();
    }
}

fn release(key: &Key, cx: &mut App) {
    if let Some(Kept { state: State::Ready(picture), .. }) = cx.default_global::<Pictures>().kept.remove(key) {
        cx.drop_image(picture, None);
    }
}

/// Checks every few seconds while anything is kept.
fn sweep_later(cx: &mut App) {
    if std::mem::replace(&mut cx.default_global::<Pictures>().sweeping, true) {
        return;
    }
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(Duration::from_secs(3)).await;
            let done = cx.update(|cx| {
                let pictures = cx.default_global::<Pictures>();
                let old = stale(pictures.kept.iter().map(|(key, k)| (key, k.bytes, k.used.elapsed())));
                old.iter().for_each(|key| release(key, cx));
                let pictures = cx.default_global::<Pictures>();
                pictures.sweeping = !pictures.kept.is_empty();
                !pictures.sweeping
            });
            if done {
                return;
            }
        }
    })
    .detach();
}

/// What to let go, given each picture's size and how long ago it was looked at.
fn stale<'a, K: Clone + 'a>(kept: impl Iterator<Item = (&'a K, usize, Duration)>) -> Vec<K> {
    let mut all: Vec<_> = kept.collect();
    all.sort_by_key(|(_, _, age)| std::cmp::Reverse(*age));
    let mut total: usize = all.iter().map(|(_, bytes, _)| bytes).sum();
    let mut out = vec![];
    for (key, bytes, age) in all {
        if age > IDLE || (total > ROOM && age > FRESH) {
            total -= bytes;
            out.push(key.clone());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Duration, ROOM, stale};

    #[test]
    fn lets_go_of_what_nobody_sees_and_never_of_what_is_on_screen() {
        let s = Duration::from_secs;
        let pick = |list: &[(u32, usize, Duration)]| stale(list.iter().map(|(k, b, a)| (k, *b, *a)));
        assert_eq!(pick(&[(1, 10, s(1)), (2, 10, s(60)), (3, 10, s(10))]), [2]);
        // Over the limit the oldest go first, and only as many as needed.
        assert_eq!(pick(&[(1, ROOM / 2, s(0)), (2, ROOM / 2, s(5)), (3, ROOM / 2, s(9))]), [3]);
        // A screen full of big pictures stays, or it would be decoded again on every frame.
        assert!(pick(&[(1, ROOM, s(0)), (2, ROOM, s(0))]).is_empty());
    }
}
