//! The one place pixel mode needs `unsafe` (guardrail #17,
//! `features/script-drawing.md` → Pixel mode):
//! - [`lua_with_ffi`] builds a Lua state with LuaJIT's `ffi` module, which
//!   mlua only allows through `unsafe`. The sandbox takes `ffi` out of the
//!   globals at once, and only the pixel API's own chunk keeps it.
//! - [`PixelBuffer`] is the memory pixel-mode drawing writes: allocated
//!   here, written by the pixel API's Lua code through a raw pointer, and
//!   read and written by Rust between those writes.
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::ptr::NonNull;

use mlua::{LightUserData, Lua, LuaOptions, StdLib};

/// A Lua state with `libs` plus `ffi`.
pub(crate) fn lua_with_ffi(libs: StdLib) -> Lua {
    // SAFETY: `ffi` can reach any memory, so it must never be visible to a
    // script. `ScriptRuntime::with_options` removes the `ffi` global before
    // any other code runs, and keeps it only in the registry, which scripts
    // can't read (no `debug` library). The pixel API's chunk is the only
    // code that gets it.
    unsafe { Lua::unsafe_new_with(libs | StdLib::FFI, LuaOptions::default()) }
}

/// 32-bit words owned by Rust and written by Lua through a pointer.
///
/// The words are allocated once, zeroed, and never move or change size;
/// they are freed on drop. Lua reaches them only through the pointer
/// [`PixelBuffer::lua_pointer`] hands out, and the pixel API's chunk uses
/// that pointer only between `begin` and `finish` of a pixel-mode `draw()`,
/// for the buffer bound at that `begin`. The buffer is replaced only between
/// draws, after which `begin` binds the new one; see `crate::pixel`.
pub struct PixelBuffer {
    ptr: NonNull<u32>,
    len: usize,
}

impl PixelBuffer {
    /// `len` zeroed words.
    pub fn new(len: usize) -> Self {
        let boxed: Box<[u32]> = vec![0u32; len.max(1)].into_boxed_slice();
        let len = boxed.len();
        let ptr = NonNull::new(Box::into_raw(boxed).cast::<u32>())
            .expect("a boxed slice's pointer is never null");
        Self { ptr, len }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The words' address, for the pixel API's chunk to cast.
    pub fn lua_pointer(&self) -> LightUserData {
        LightUserData(self.ptr.as_ptr().cast::<c_void>())
    }

    /// The words, to read.
    pub fn words(&self) -> &[u32] {
        // SAFETY: `ptr` and `len` come from a live boxed slice, freed only
        // in `drop`. Lua writes through the pointer only while a pixel-mode
        // draw's Lua code runs; Rust code runs either between draws or
        // inside a callback that Lua is suspended in, so no write happens
        // while this borrow lives (everything is on one thread).
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }

    /// The words, to write.
    pub fn words_mut(&mut self) -> &mut [u32] {
        // SAFETY: as in `words`; `&mut self` keeps Rust's own borrows
        // exclusive.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }
}

impl Drop for PixelBuffer {
    fn drop(&mut self) {
        let slice = std::ptr::slice_from_raw_parts_mut(self.ptr.as_ptr(), self.len);
        // SAFETY: `slice` is exactly what `Box::into_raw` returned in `new`,
        // and it's freed only here.
        drop(unsafe { Box::from_raw(slice) });
    }
}

impl std::fmt::Debug for PixelBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PixelBuffer({} words)", self.len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_start_zeroed_and_keep_writes() {
        let mut b = PixelBuffer::new(6);
        assert_eq!(b.words(), [0; 6]);
        b.words_mut()[5] = 7;
        assert_eq!(b.words()[5], 7);
        assert_eq!(PixelBuffer::new(0).len(), 1);
    }
}
