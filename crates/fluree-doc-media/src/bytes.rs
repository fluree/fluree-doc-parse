//! A cursor over a byte slice whose every read is checked: a field past the
//! end is `None`, never a panic, and no read allocates.

/// A position in `data`, moved by each read.
#[derive(Clone, Copy)]
pub(crate) struct Cursor<'a> {
    data: &'a [u8],
    at: usize,
}

impl<'a> Cursor<'a> {
    pub(crate) fn new(data: &'a [u8]) -> Self {
        Cursor { data, at: 0 }
    }

    pub(crate) fn at(data: &'a [u8], at: usize) -> Self {
        Cursor { data, at }
    }

    pub(crate) fn pos(&self) -> usize {
        self.at
    }

    pub(crate) fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let s = self.data.get(self.at..end)?;
        self.at = end;
        Some(s)
    }

    pub(crate) fn skip(&mut self, n: usize) -> Option<()> {
        self.take(n).map(|_| ())
    }

    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N)?.try_into().ok()
    }

    pub(crate) fn u8(&mut self) -> Option<u8> {
        Some(self.array::<1>()?[0])
    }

    pub(crate) fn u16_be(&mut self) -> Option<u16> {
        self.array().map(u16::from_be_bytes)
    }

    pub(crate) fn u32_be(&mut self) -> Option<u32> {
        self.array().map(u32::from_be_bytes)
    }

    pub(crate) fn u64_be(&mut self) -> Option<u64> {
        self.array().map(u64::from_be_bytes)
    }

    pub(crate) fn u16_le(&mut self) -> Option<u16> {
        self.array().map(u16::from_le_bytes)
    }

    pub(crate) fn u32_le(&mut self) -> Option<u32> {
        self.array().map(u32::from_le_bytes)
    }

    pub(crate) fn u64_le(&mut self) -> Option<u64> {
        self.array().map(u64::from_le_bytes)
    }

    pub(crate) fn fourcc(&mut self) -> Option<[u8; 4]> {
        self.array()
    }
}

/// `n` units of `1 / rate` second, in milliseconds; `None` for a rate of
/// zero or a time past what a `u64` of milliseconds holds.
pub(crate) fn ms(n: u64, rate: u64) -> Option<u64> {
    if rate == 0 {
        return None;
    }
    let v = u128::from(n) * 1000 / u128::from(rate);
    u64::try_from(v).ok()
}

/// A four-character code as text, for a codec no table names: its printable
/// ASCII kept, anything else as `?`.
pub(crate) fn fourcc_name(code: &[u8]) -> String {
    code.iter()
        .map(|&b| {
            if b.is_ascii_graphic() || b == b' ' {
                b as char
            } else {
                '?'
            }
        })
        .collect::<String>()
        .trim_end()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_past_the_end_is_none_and_moves_nothing() {
        let mut c = Cursor::new(&[1, 2, 3]);
        assert_eq!(c.u16_be(), Some(0x0102));
        assert_eq!(c.u16_be(), None);
        assert_eq!(c.pos(), 2);
        assert_eq!(c.u8(), Some(3));
        assert_eq!(Cursor::at(&[1], usize::MAX).take(2), None);
    }

    #[test]
    fn a_time_with_no_rate_or_past_a_u64_is_none() {
        assert_eq!(ms(48_000, 48_000), Some(1000));
        assert_eq!(ms(1, 0), None);
        assert_eq!(ms(u64::MAX, 1), None);
    }
}
