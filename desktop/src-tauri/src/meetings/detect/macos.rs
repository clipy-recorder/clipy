//! The processes using a microphone, from Core Audio's process objects
//! (macOS 14.2 and later). Earlier macOS has no such list, so nothing is
//! detected there and meeting notes are recorded by hand.

use std::ffi::{c_char, c_void, CStr};

type AudioObjectId = u32;
type OsStatus = i32;

#[repr(C)]
struct PropertyAddress {
    selector: u32,
    scope: u32,
    element: u32,
}

#[link(name = "CoreAudio", kind = "framework")]
extern "C" {
    fn AudioObjectGetPropertyDataSize(
        object: AudioObjectId,
        address: *const PropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
    ) -> OsStatus;
    fn AudioObjectGetPropertyData(
        object: AudioObjectId,
        address: *const PropertyAddress,
        qualifier_size: u32,
        qualifier: *const c_void,
        size: *mut u32,
        data: *mut c_void,
    ) -> OsStatus;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFStringGetCString(
        string: *const c_void,
        buffer: *mut c_char,
        size: isize,
        encoding: u32,
    ) -> u8;
    fn CFRelease(object: *const c_void);
}

const fn four(code: &[u8; 4]) -> u32 {
    u32::from_be_bytes(*code)
}

const SYSTEM_OBJECT: AudioObjectId = 1;
const SCOPE_GLOBAL: u32 = four(b"glob");
const ELEMENT_MAIN: u32 = 0;
const PROCESS_OBJECT_LIST: u32 = four(b"prs#");
const PROCESS_PID: u32 = four(b"ppid");
const PROCESS_BUNDLE_ID: u32 = four(b"pbid");
const PROCESS_IS_RUNNING_INPUT: u32 = four(b"piri");
const UTF8: u32 = 0x0800_0100;

fn address(selector: u32) -> PropertyAddress {
    PropertyAddress {
        selector,
        scope: SCOPE_GLOBAL,
        element: ELEMENT_MAIN,
    }
}

fn read_u32(object: AudioObjectId, selector: u32) -> Option<u32> {
    let address = address(selector);
    let mut value = 0u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    // SAFETY: `value` is a u32 and `size` says so.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &address,
            0,
            std::ptr::null(),
            &mut size,
            (&mut value as *mut u32).cast(),
        )
    };
    (status == 0).then_some(value)
}

fn bundle_id(object: AudioObjectId) -> Option<String> {
    let address = address(PROCESS_BUNDLE_ID);
    let mut string: *const c_void = std::ptr::null();
    let mut size = std::mem::size_of::<*const c_void>() as u32;
    // SAFETY: the property is a CFStringRef the caller owns.
    let status = unsafe {
        AudioObjectGetPropertyData(
            object,
            &address,
            0,
            std::ptr::null(),
            &mut size,
            (&mut string as *mut *const c_void).cast(),
        )
    };
    if status != 0 || string.is_null() {
        return None;
    }
    let mut buffer = [0 as c_char; 512];
    // SAFETY: `string` is a valid CFString; the buffer is as long as said.
    let ok =
        unsafe { CFStringGetCString(string, buffer.as_mut_ptr(), buffer.len() as isize, UTF8) };
    // SAFETY: we own the reference the property returned.
    unsafe { CFRelease(string) };
    if ok == 0 {
        return None;
    }
    // SAFETY: CFStringGetCString wrote a NUL-terminated string.
    let id = unsafe { CStr::from_ptr(buffer.as_ptr()) }
        .to_string_lossy()
        .into_owned();
    (!id.is_empty()).then_some(id)
}

/// Bundle ids of the other processes recording from any input right now.
pub(crate) fn mic_clients() -> Vec<String> {
    let address = address(PROCESS_OBJECT_LIST);
    let mut size = 0u32;
    // SAFETY: plain size query.
    let status = unsafe {
        AudioObjectGetPropertyDataSize(SYSTEM_OBJECT, &address, 0, std::ptr::null(), &mut size)
    };
    if status != 0 || size == 0 {
        return Vec::new();
    }
    let count = size as usize / std::mem::size_of::<AudioObjectId>();
    let mut objects = vec![0 as AudioObjectId; count];
    // SAFETY: `objects` holds `size` bytes.
    let status = unsafe {
        AudioObjectGetPropertyData(
            SYSTEM_OBJECT,
            &address,
            0,
            std::ptr::null(),
            &mut size,
            objects.as_mut_ptr().cast(),
        )
    };
    if status != 0 {
        return Vec::new();
    }
    objects.truncate(size as usize / std::mem::size_of::<AudioObjectId>());
    let own = std::process::id();
    objects
        .into_iter()
        .filter(|&object| read_u32(object, PROCESS_IS_RUNNING_INPUT).is_some_and(|v| v != 0))
        .filter(|&object| read_u32(object, PROCESS_PID).is_some_and(|pid| pid != own))
        .filter_map(bundle_id)
        .collect()
}
