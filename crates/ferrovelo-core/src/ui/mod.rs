//! Screens and widgets, drawn onto any `DrawTarget<Color = Gray4>`.

pub mod group;
pub mod nav;
pub mod ride;
pub mod segment;
pub mod sleep;
pub mod test_pattern;

/// A fixed-capacity string for formatting values without an allocator.
pub struct StrBuf<const N: usize> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> Default for StrBuf<N> {
    fn default() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }
}

impl<const N: usize> StrBuf<N> {
    pub fn as_str(&self) -> &str {
        // Only whole `&str`s are ever appended, so this is always valid UTF-8.
        core::str::from_utf8(&self.buf[..self.len]).unwrap_or("")
    }
}

impl<const N: usize> core::fmt::Write for StrBuf<N> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let end = self.len + s.len();
        if end > N {
            return Err(core::fmt::Error);
        }
        self.buf[self.len..end].copy_from_slice(s.as_bytes());
        self.len = end;
        Ok(())
    }
}

/// Formats into a [`StrBuf`], truncating to empty on overflow.
#[macro_export]
macro_rules! fmt_buf {
    ($n:literal, $($arg:tt)*) => {{
        let mut b = $crate::ui::StrBuf::<$n>::default();
        if core::fmt::Write::write_fmt(&mut b, format_args!($($arg)*)).is_err() {
            b = $crate::ui::StrBuf::default();
        }
        b
    }};
}
