// Isolated regression helper: probe a chord without sending keyboard input.
#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterHotKey(window: *mut core::ffi::c_void, id: i32, modifiers: u32, key: u32) -> i32;
    fn UnregisterHotKey(window: *mut core::ffi::c_void, id: i32) -> i32;
}

fn main() {
    let key = std::env::args().nth(1).unwrap().parse().unwrap();
    let available = unsafe { RegisterHotKey(core::ptr::null_mut(), 1, 1 | 2 | 4, key) != 0 };
    if available {
        unsafe { UnregisterHotKey(core::ptr::null_mut(), 1) };
    }
    println!("{available}");
}
