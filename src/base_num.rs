use num_traits::ToPrimitive;

cfg_if::cfg_if! {
    if #[cfg(feature="base_num_f64")] {
        pub(crate) type BaseNumT = f64;
        pub(crate) type BaseAtomicT = atomic_float::AtomicF64;
        pub(crate) use std::f64::consts as BaseNumConsts;
    } else {
        pub(crate) type BaseNumT = f32;
        pub(crate) type BaseAtomicT = atomic_float::AtomicF32;
        pub(crate) use std::f32::consts as BaseNumConsts;
    }
    // NB: supporting e.g. fixed-point will require more changes than just switching types.
}

cfg_if::cfg_if! {
    if #[cfg(feature="base_num_i64")] {
        pub(crate) type BaseIntNumT = i64;
        #[allow(unused)]
        pub(crate) type BaseUIntNumT = u64;
        pub(crate) type BaseAtomicIntNumT = std::sync::atomic::AtomicI64;
        pub(crate) fn base_num_to_base_int(val: BaseNumT) -> BaseIntNumT {
            val.to_i64().unwrap_or_default()
        }
    } else {
        pub(crate) type BaseIntNumT = i32;
        #[allow(unused)]
        pub(crate) type BaseUIntNumT = u32;
        pub(crate) type BaseAtomicIntNumT = std::sync::atomic::AtomicI32;
        pub(crate) fn base_num_to_base_int(val: BaseNumT) -> BaseIntNumT {
            val.to_i32().unwrap_or_default()
        }
    }
}
