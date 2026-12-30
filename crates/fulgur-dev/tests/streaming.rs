#![cfg(unix)]

#[path = "../../fulgur-cli/tests/support/live_page.rs"]
mod live;

#[test]
fn page_before_input_eof() {
    for tagged in [false, true] {
        live::live_page_with_profile(
            env!("CARGO_BIN_EXE_fulgur-dev"),
            tagged,
            false,
            None,
            None,
            None,
        );
    }
}

#[test]
#[ignore = "requires veraPDF"]
fn checked_page_before_input_eof() {
    live::live_page_with_profile(
        env!("CARGO_BIN_EXE_fulgur-dev"),
        true,
        true,
        None,
        None,
        None,
    );
}
