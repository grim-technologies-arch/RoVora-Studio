//! The see-through window. Windows 10 and 11 need different materials for it.

use gpui_kit::{Window, WindowBackgroundAppearance};

/// Sets the material behind the window and returns the strength to paint with.
/// That is 0 when Windows itself has transparency switched off: the window is then solid.
pub fn apply(strength: f32, window: &Window) -> f32 {
    if strength < 0.1 || !allowed() {
        window.set_background_appearance(WindowBackgroundAppearance::Opaque);
        return 0.0;
    }
    window.set_background_appearance(WindowBackgroundAppearance::Blurred);
    #[cfg(windows)]
    if build() < WINDOWS_11 {
        blur(window);
        // This blur does not darken what is behind it, so our own tint has to do more.
        return strength * 0.75;
    }
    strength
}

/// Settings, Personalisation, Colours, Transparency effects.
fn allowed() -> bool {
    #[cfg(windows)]
    if windows::UI::ViewManagement::UISettings::new().and_then(|s| s.AdvancedEffectsEnabled()).is_ok_and(|on| !on) {
        return false;
    }
    true
}

#[cfg(windows)]
const WINDOWS_11: u32 = 22000;

/// The real build number. Older calls answer with an earlier Windows.
#[cfg(windows)]
fn build() -> u32 {
    let mut version = windows::Win32::System::SystemInformation::OSVERSIONINFOW { dwOSVersionInfoSize: size_of::<windows::Win32::System::SystemInformation::OSVERSIONINFOW>() as u32, ..Default::default() };
    // SAFETY: the structure is ours and carries its own size.
    let _ = unsafe { windows::Wdk::System::SystemServices::RtlGetVersion(&mut version) };
    version.dwBuildNumber
}

/// On Windows 10 the acrylic the interface library asks for makes the window trail far behind the
/// mouse while it is moved. The plain blur looks the same under our tint and does not.
/// Both come from the same Windows call, which has no public header.
#[cfg(windows)]
fn blur(window: &Window) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::{
        Win32::{Foundation::HWND, System::LibraryLoader::{GetModuleHandleW, GetProcAddress}},
        core::{BOOL, s, w},
    };
    #[repr(C)]
    struct Accent {
        state: u32,
        flags: u32,
        colour: u32,
        animation: u32,
    }
    #[repr(C)]
    struct Attribute {
        which: u32,
        data: *mut Accent,
        size: usize,
    }
    const ACCENT_POLICY: u32 = 19;
    const BLUR_BEHIND: u32 = 3;
    let Ok(RawWindowHandle::Win32(handle)) = HasWindowHandle::window_handle(window).map(|h| h.as_raw()) else { return };
    let mut accent = Accent { state: BLUR_BEHIND, flags: 0, colour: 0, animation: 0 };
    let mut attribute = Attribute { which: ACCENT_POLICY, data: &mut accent, size: size_of::<Accent>() };
    // SAFETY: the function is looked up by name with the signature it has had since Windows 10 came out,
    // and both structures live until it returns.
    unsafe {
        let Ok(user32) = GetModuleHandleW(w!("user32.dll")) else { return };
        let Some(set) = GetProcAddress(user32, s!("SetWindowCompositionAttribute")) else { return };
        let set: unsafe extern "system" fn(HWND, *mut Attribute) -> BOOL = std::mem::transmute(set);
        let _ = set(HWND(handle.hwnd.get() as _), &mut attribute);
    }
}
