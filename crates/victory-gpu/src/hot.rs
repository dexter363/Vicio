//! Reloadable functions. A hot module
//! declares each one through [`reloadable!`]: in the normal build a plain
//! function; in the hot build's runtime a slot that starts at the built-in
//! body and a wrapper that calls through it; in a hot image the body and its
//! table entry. `victory-runtime` loads images and stages their bodies; the
//! slots of an image are swapped together at a present ([`at_present`]).

/// Declares one reloadable function of a hot module.
#[macro_export]
#[doc(hidden)]
macro_rules! reloadable {
    ($(#[$meta:meta])* $vis:vis fn $name:ident($($arg:ident: $ty:ty),* $(,)?) $(-> $ret:ty)? $body:block) => {
        #[cfg(any(not(victory_hot), victory_hot_image))]
        $(#[$meta])*
        $vis fn $name($($arg: $ty),*) $(-> $ret)? $body

        #[cfg(victory_hot_image)]
        const _: () = {
            #[used]
            #[unsafe(link_section = ".vhot$m")]
            static ENTRY: $crate::hot::HotFn = $crate::hot::HotFn {
                name: stringify!($name),
                signature: stringify!(fn($($ty),*) $(-> $ret)?),
                body_hash: $crate::hot::hash(stringify!($body)),
                slot: None,
                body: $name as fn($($ty),*) $(-> $ret)? as *const (),
            };
        };

        #[cfg(all(victory_hot, not(victory_hot_image)))]
        $(#[$meta])*
        $vis fn $name($($arg: $ty),*) $(-> $ret)? {

            fn builtin($($arg: $ty),*) $(-> $ret)? $body

            static SLOT: ::std::sync::atomic::AtomicPtr<()> =
                ::std::sync::atomic::AtomicPtr::new(builtin as fn($($ty),*) $(-> $ret)? as *mut ());
            #[used]
            #[unsafe(link_section = ".vhot$m")]
            static ENTRY: $crate::hot::HotFn = $crate::hot::HotFn {
                name: stringify!($name),
                signature: stringify!(fn($($ty),*) $(-> $ret)?),
                body_hash: $crate::hot::hash(stringify!($body)),
                slot: Some(&SLOT),
                body: builtin as fn($($ty),*) $(-> $ret)? as *const (),
            };

            $crate::hot::invoke(&SLOT, |body| {
                // SAFETY: matching validates the signature and images remain mapped.
                let body = unsafe { ::std::mem::transmute::<*const (), fn($($ty),*) $(-> $ret)?>(body) };
                body($($arg),*)
            })
        }
    };
}

/// The bounds of the `.vhot` section of the module (DLL) it is expanded in,
/// and `hot_entries`, the [`HotFn`]s the linker placed between them.
#[macro_export]
#[doc(hidden)]
macro_rules! hot_section {
    () => {
        #[used]
        #[unsafe(link_section = ".vhot$a")]
        static HOT_START: [$crate::hot::HotFn; 0] = [];
        #[used]
        #[unsafe(link_section = ".vhot$z")]
        static HOT_END: [$crate::hot::HotFn; 0] = [];

        /// The reloadable functions linked into this DLL.
        pub fn hot_entries() -> &'static [$crate::hot::HotFn] {

            let start = ::std::hint::black_box(HOT_START.as_ptr());
            let end = ::std::hint::black_box(HOT_END.as_ptr());
            let count = (end as usize - start as usize) / ::std::mem::size_of::<$crate::hot::HotFn>();

            // SAFETY: the linker sorts `.vhot$a`, `.vhot$m`, `.vhot$z` by the
            // part after `$`, so every entry lies between the two bounds.
            unsafe { ::std::slice::from_raw_parts(start, count) }
        }
    };
}

#[cfg(victory_hot)]
pub use runtime::*;

#[cfg(victory_hot)]
mod runtime {
    use std::cell::Cell;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};

    /// One reloadable function: in the runtime with its slot, in an image
    /// without one.
    #[repr(C)]
    pub struct HotFn {
        pub name: &'static str,
        pub signature: &'static str,
        /// [`hash`] of the body's tokens: whether an image changes it.
        pub body_hash: u64,
        pub slot: Option<&'static AtomicPtr<()>>,
        pub body: *const (),
    }

    // SAFETY: `body` is a function's address, never written.
    unsafe impl Sync for HotFn {}

    /// FNV-1a, usable in a static's initializer.
    pub const fn hash(text: &str) -> u64 {

        let bytes = text.as_bytes();
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut i = 0;
        while i < bytes.len() {
            hash = (hash ^ bytes[i] as u64).wrapping_mul(0x0100_0000_01b3);
            i += 1;
        }

        hash
    }

    crate::hot_section!();

    /// The bodies of one image, matched to the runtime's slots.
    pub struct Swap {
        /// The image's file name.
        pub image: String,
        pub generation: u32,
        pub bodies: Vec<(&'static AtomicPtr<()>, *const ())>,
        /// Slots whose body differs from the one in them now.
        pub changed: usize,
    }

    // SAFETY: the pointers are functions of an image that is never unloaded.
    unsafe impl Send for Swap {}
    // SAFETY: published snapshots are immutable; function images remain mapped.
    unsafe impl Sync for Swap {}

    static STAGED: Mutex<Option<Swap>> = Mutex::new(None);
    static WAITING: AtomicBool = AtomicBool::new(false);
    static ACTIVE: AtomicPtr<Swap> = AtomicPtr::new(std::ptr::null_mut());
    thread_local! {
        static PINNED: Cell<Option<*const Swap>> = const { Cell::new(None) };
    }

    /// One outer hot call and its nested hot calls use one immutable selection.
    /// A null selection pins builtin code, including across a concurrent swap.
    pub fn invoke<R>(slot: &'static AtomicPtr<()>, call: impl FnOnce(*const ()) -> R) -> R {
        struct Pin(Option<*const Swap>);
        impl Drop for Pin {
            fn drop(&mut self) { PINNED.with(|pin| pin.set(self.0)); }
        }
        let previous = PINNED.with(Cell::get);
        let selected = previous.unwrap_or_else(|| ACTIVE.load(Ordering::Acquire).cast_const());
        PINNED.with(|pin| pin.set(Some(selected)));
        let _pin = Pin(previous);
        let body = if selected.is_null() {
            slot.load(Ordering::Acquire).cast_const()
        } else {
            // SAFETY: snapshots are leaked on publication and never mutated.
            let table = unsafe { &*selected };
            table.bodies.iter().find(|(cell, _)| std::ptr::eq(*cell, slot))
                .map_or_else(|| slot.load(Ordering::Acquire).cast_const(), |(_, body)| *body)
        };
        call(body)
    }

    /// The generation attached to the actual published table.
    pub fn active_generation() -> u32 {
        let table = ACTIVE.load(Ordering::Acquire);
        if table.is_null() { 0 } else {
            // SAFETY: snapshots remain alive for process lifetime.
            unsafe { (*table).generation }
        }
    }

    /// The generation of the image in the slots (0: the built-in bodies).
    pub static GENERATION: AtomicU32 = AtomicU32::new(0);

    /// Puts `swap` in the slots at the next present, in place of any image
    /// staged before it.
    pub fn stage(swap: Swap) {

        *STAGED.lock().unwrap_or_else(|e| e.into_inner()) = Some(swap);
        WAITING.store(true, Ordering::Release);
    }

    /// Whether an image waits for the next present.
    pub fn staged() -> bool {

        WAITING.load(Ordering::Acquire)
    }

    /// The frame boundary: swaps the slots of a staged image, all of them.
    #[inline]
    pub fn at_present() {

        if WAITING.load(Ordering::Acquire) {
            swap_staged();
        }
    }

    #[cold]
    fn swap_staged() {

        WAITING.store(false, Ordering::Release);
        let Some(swap) = STAGED.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };

        let line = format!(
            "victory-hot: {} took effect at a present as generation {}: {} of {} slots changed",
            swap.image,
            swap.generation,
            swap.changed,
            swap.bodies.len()
        );
        let generation = swap.generation;
        tracing::info!(image = %swap.image, generation = swap.generation, changed = swap.changed, slots = swap.bodies.len(), "{line}");
        // One release publishes every address. Retaining the old table lets pinned calls finish.
        ACTIVE.store(Box::into_raw(Box::new(swap)), Ordering::Release);
        GENERATION.store(generation, Ordering::Release);
        eprintln!("{line}");
    }
}
