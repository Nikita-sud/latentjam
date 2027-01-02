// Copyright (c) 2026 LatentJam Project
// SPDX-License-Identifier: Apache-2.0

//! Loops compiled twice: for what every processor of its kind has, and on x86-64 also for AVX2,
//! taken where the processor has it. For this crate's samples and for the decoders built on it.
//!
//! The two forms are one source, whose loops the compiler makes vector code of. It may not
//! reorder a sum or fuse a product with one, and nothing here is compiled for FMA: every value is
//! the scalar operation's, rounded once, at either width, so the bits do not depend on it. The
//! wide form is compiled for BMI and LZCNT too, which the shifts of bit readers gain from; they
//! come with AVX2 in the processors there are, and are checked for all the same.

/// Whether code compiled for AVX2, BMI and LZCNT may run.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
pub fn has_wide() -> bool {
    // Asked for so often that four looks, one for each, would show.
    static HAS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *HAS.get_or_init(|| {
        is_x86_feature_detected!("avx2")
            && is_x86_feature_detected!("bmi1")
            && is_x86_feature_detected!("bmi2")
            && is_x86_feature_detected!("lzcnt")
    })
}

/// `widest!(fn name(arguments) -> R = body)`: `body(arguments)`, compiled for AVX2 where the
/// processor has it. `body` and what it calls in its loops must be `#[inline(always)]`, to be
/// compiled as part of the function for AVX2. `body` itself is what every processor runs, for the
/// tests to compare with.
#[doc(hidden)]
#[macro_export]
macro_rules! widest {
    ($(#[$attribute:meta])* $see:vis fn $name:ident($($arg:ident: $kind:ty),* $(,)?) $(-> $out:ty)? = $body:path) => {
        $(#[$attribute])*
        $see fn $name($($arg: $kind),*) $(-> $out)? {
            #[cfg(target_arch = "x86_64")]
            if $crate::wide::has_wide() {
                #[target_feature(enable = "avx2,bmi1,bmi2,lzcnt")]
                #[allow(clippy::too_many_arguments)]
                fn wide($($arg: $kind),*) $(-> $out)? {
                    $body($($arg),*)
                }
                // SAFETY: the processor has what the function is compiled for, which is all it
                // asks for.
                #[allow(unsafe_code)]
                return unsafe { wide($($arg),*) };
            }
            $body($($arg),*)
        }
    };
}
