#[cfg(windows)]
pub mod com;
pub mod excel;
pub mod hangul;
pub mod opc;
pub mod pdf;
#[cfg(windows)]
pub mod session;
pub mod word;

#[cfg(windows)]
#[macro_export]
macro_rules! args {
    ($($value:expr),* $(,)?) => { &[$($crate::com::V::from($value)),*] };
}
