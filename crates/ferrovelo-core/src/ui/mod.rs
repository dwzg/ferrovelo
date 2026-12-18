//! Screens and widgets, drawn onto any `DrawTarget<Color = Gray4>`.

pub mod drawer;
pub mod font;
pub mod group;
pub mod kit;
pub mod nav;
pub mod ride;
pub mod screens;
pub mod sleep;
pub mod test_pattern;

/// A short name that fits in a `Copy` struct: a street, a route, a rider.
/// Longer text is cut at a character boundary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Name<const N: usize> {
    bytes: [u8; N],
    len: u8,
}

impl<const N: usize> Default for Name<N> {
    fn default() -> Self {
        Self {
            bytes: [0; N],
            len: 0,
        }
    }
}

impl<const N: usize> Name<N> {
    pub fn new(s: &str) -> Self {
        let mut end = s.len().min(N).min(u8::MAX as usize);
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        let mut bytes = [0; N];
        bytes[..end].copy_from_slice(&s.as_bytes()[..end]);
        Self {
            bytes,
            len: end as u8,
        }
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(&self.bytes[..self.len as usize]).unwrap_or("")
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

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

#[cfg(test)]
mod tests {
    use super::Name;

    #[test]
    fn names_cut_at_character_boundaries() {
        assert_eq!(Name::<8>::new("Hauptstraße").as_str(), "Hauptstr");
        assert_eq!(Name::<10>::new("Hauptstraße").as_str(), "Hauptstra");
        assert_eq!(Name::<4>::new("").as_str(), "");
    }
}
