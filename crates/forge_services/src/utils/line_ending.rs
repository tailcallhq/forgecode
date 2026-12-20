/// Detects the dominant line ending of `source`.
///
/// A single stray CRLF in an otherwise LF file must not flip the whole file to
/// CRLF, so CRLF wins only when it is strictly more frequent than bare LF.
pub fn detect_line_ending(source: &str) -> &'static str {
    let lf = source.matches('\n').count();
    let crlf = source.matches("\r\n").count();
    if crlf > lf - crlf { "\r\n" } else { "\n" }
}

#[cfg(test)]
mod tests {
    use pretty_assertions::assert_eq;

    use super::*;

    #[test]
    fn test_detect_line_ending_mostly_lf_with_one_crlf() {
        let fixture = "a\nb\nc\r\nd\ne\n";
        let actual = detect_line_ending(fixture);
        let expected = "\n";
        assert_eq!(actual, expected);
    }

    #[test]
    fn test_detect_line_ending_mostly_crlf_with_one_lf() {
        let fixture = "a\r\nb\r\nc\nd\r\n";
        let actual = detect_line_ending(fixture);
        let expected = "\r\n";
        assert_eq!(actual, expected);
    }

    #[test]
    fn test_detect_line_ending_no_newline() {
        let fixture = "single line";
        let actual = detect_line_ending(fixture);
        let expected = "\n";
        assert_eq!(actual, expected);
    }
}
