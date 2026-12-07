//! Small Core Foundation helpers on top of raw CF calls, kept separate so the rest of the
//! backend reads like the Apple APIs it wraps.

use std::ffi::c_void;

use objc2_core_foundation::{CFArray, CFDictionary, CFRetained, CFString, CFType};

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFArrayGetCount(array: *const c_void) -> isize;
    fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
    fn CFDictionaryGetValue(dict: *const c_void, key: *const c_void) -> *const c_void;
    fn CFGetTypeID(cf: *const c_void) -> usize;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(b: *const c_void) -> u8;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(number: *const c_void, the_type: isize, value_ptr: *mut c_void) -> u8;
}

const K_CF_NUMBER_SINT64_TYPE: isize = 4;

pub fn dict(pairs: &[(&CFString, &CFType)]) -> CFRetained<CFDictionary<CFString, CFType>> {
    let keys: Vec<&CFString> = pairs.iter().map(|(k, _)| *k).collect();
    let values: Vec<&CFType> = pairs.iter().map(|(_, v)| *v).collect();
    CFDictionary::from_slices(&keys, &values)
}

pub fn array(values: &[&CFType]) -> CFRetained<CFArray<CFType>> {
    CFArray::from_objects(values)
}

fn first_attachment_value(attachments: &CFArray, key: &CFType) -> Option<*const c_void> {
    let array = attachments as *const CFArray as *const c_void;
    unsafe {
        if CFArrayGetCount(array) < 1 {
            return None;
        }
        let dict = CFArrayGetValueAtIndex(array, 0);
        if dict.is_null() {
            return None;
        }
        let value = CFDictionaryGetValue(dict, key as *const CFType as *const c_void);
        (!value.is_null()).then_some(value)
    }
}

/// Reads a boolean from the first dictionary of a sample-attachments array.
pub fn first_attachment_bool(attachments: &CFArray, key: &CFType) -> Option<bool> {
    let value = first_attachment_value(attachments, key)?;
    unsafe { (CFGetTypeID(value) == CFBooleanGetTypeID()).then(|| CFBooleanGetValue(value) != 0) }
}

/// Reads an integer from the first dictionary of a sample-attachments array.
pub fn first_attachment_i64(attachments: &CFArray, key: &CFType) -> Option<i64> {
    let value = first_attachment_value(attachments, key)?;
    unsafe {
        if CFGetTypeID(value) != CFNumberGetTypeID() {
            return None;
        }
        let mut out = 0i64;
        (CFNumberGetValue(value, K_CF_NUMBER_SINT64_TYPE, &mut out as *mut i64 as *mut c_void) != 0).then_some(out)
    }
}
