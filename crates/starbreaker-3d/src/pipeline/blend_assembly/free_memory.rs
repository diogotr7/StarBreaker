//! Gives the memory that the base writer freed back to the system (`give_back`).
//!
//! glibc keeps freed blocks for later use. After the textures are written that is most of the
//! process's RAM, and the mesh and scene stages would add their own on top of it.

/// Return the free pages of the heap to the system. Only glibc has this call; elsewhere nothing happens.
pub(super) fn give_back() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        unsafe extern "C" {
            fn malloc_trim(pad: usize) -> std::ffi::c_int;
        }
        // SAFETY: the signature is the one of `malloc.h`. The call is thread-safe and touches only free memory.
        // The result says only if any memory was released, and both answers are fine.
        unsafe { malloc_trim(0) };
    }
}
