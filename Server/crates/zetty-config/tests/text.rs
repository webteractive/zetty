use zetty_config::text::{file_bool, file_duration, lines, swift_trim};

#[test]
fn swift_trim_keeps_cr_and_lf() {
    assert_eq!(swift_trim("\u{a0} x\t"), "x");
    assert_eq!(swift_trim("x\r"), "x\r");
    assert_eq!(swift_trim("\nx"), "\nx");
    assert_eq!(swift_trim("\u{3000}\u{2009}x\u{202f}"), "x");
    assert_eq!(swift_trim("\u{85}x\u{2028}"), "\u{85}x\u{2028}");
    assert_eq!(swift_trim(" \t "), "");
}

// P1: Swift read a CRLF file as one line.
#[test]
fn lines_read_a_crlf_file_line_by_line() {
    let got: Vec<&str> = lines("a = 1\r\nb = 2\r\n\r\nc\r\r\n").collect();
    assert_eq!(got, vec!["a = 1", "b = 2", "", "c\r", ""]);
    let lf: Vec<&str> = lines("a\nb").collect();
    assert_eq!(lf, vec!["a", "b"]);
    assert_eq!(lines("").collect::<Vec<_>>(), vec![""]);
}

#[test]
fn file_bool_is_lenient() {
    for yes in ["true", "YES", "On", "1"] {
        assert!(file_bool(yes), "{yes}");
    }
    for no in ["false", "no", "0", "ture", "", "2"] {
        assert!(!file_bool(no), "{no}");
    }
}

#[test]
fn file_duration_reads_the_files_forms() {
    assert_eq!(file_duration("90"), 90.0);
    assert_eq!(file_duration("90s"), 90.0);
    assert_eq!(file_duration("60m"), 3600.0);
    assert_eq!(file_duration("2h"), 7200.0);
    assert_eq!(file_duration(" 2H "), 7200.0);
    assert_eq!(file_duration("0.5"), 0.5);
    assert_eq!(file_duration("1e3"), 1000.0);
    for off in ["off", "false", "", "x", "-5m", "1x", "m"] {
        assert_eq!(file_duration(off), 0.0, "{off}");
    }
}

// P2: Swift trapped on the next save.
#[test]
fn a_non_finite_duration_is_off() {
    for raw in ["inf", "nan", "infinity", "1e300h", "1e300", "-inf"] {
        assert_eq!(file_duration(raw), 0.0, "{raw}");
    }
}

// P3.
#[test]
fn a_hex_float_is_unreadable() {
    assert_eq!(file_duration("0x10"), 0.0);
    assert_eq!(file_duration("0x1p4"), 0.0);
}
