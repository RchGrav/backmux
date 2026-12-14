//! Streaming UTF-8 after byte-level filters such as credential masking.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Decoder {
    pending: Vec<u8>,
}

impl Decoder {
    /// Retain only the incomplete final code point. Replace malformed bytes
    /// immediately so later output remains readable.
    pub fn push(&mut self, mut bytes: Vec<u8>, end: bool) -> String {
        if !self.pending.is_empty() {
            bytes.splice(..0, self.pending.drain(..));
        }
        let error = match String::from_utf8(bytes) {
            Ok(text) => return text,
            Err(err) => err,
        };
        let mut rest = error.as_bytes();
        let mut text = String::with_capacity(rest.len());
        let mut fault = error.utf8_error();
        loop {
            let (valid, tail) = rest.split_at(fault.valid_up_to());
            text.push_str(std::str::from_utf8(valid).unwrap());
            let Some(n) = fault.error_len() else {
                if end {
                    text.push(char::REPLACEMENT_CHARACTER);
                } else {
                    self.pending.extend_from_slice(tail);
                }
                return text;
            };
            text.push(char::REPLACEMENT_CHARACTER);
            rest = &tail[n..];
            match std::str::from_utf8(rest) {
                Ok(valid) => {
                    text.push_str(valid);
                    return text;
                }
                Err(next) => fault = next,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_split_of_valid_malformed_and_incomplete_input_matches_a_single_read() {
        let bytes = b"\xffstart\xc3\xa9\xf0\x9f\x9a\x80\xc3\xff\xe2\x9c\x93\xf0\x9f";
        for partition in 0..=bytes.len() {
            let mut decoder = Decoder::default();
            let mut text = decoder.push(bytes[..partition].to_vec(), false);
            assert!(decoder.pending.len() <= 3);
            text.push_str(&decoder.push(bytes[partition..].to_vec(), true));
            assert!(decoder.pending.is_empty());
            assert_eq!(text, String::from_utf8_lossy(bytes));
        }
    }
}
