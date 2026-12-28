//! StackSafe 0.1.4 pins its macro exactly. The 1.0.3 attribute generates the
//! same maybe_grow/with_protected calls but reports errors with syn. Remove
//! this adapter and the Cargo patch when GPUI no longer requires 0.1.
pub use upstream::stacksafe;
