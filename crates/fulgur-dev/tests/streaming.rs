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

#[test]
fn stdin_page_before_eof() {
    live::live_stdin(env!("CARGO_BIN_EXE_fulgur-dev"), false);
}

#[test]
#[ignore = "requires veraPDF"]
fn checked_stdin_page_before_eof() {
    live::live_stdin(env!("CARGO_BIN_EXE_fulgur-dev"), true);
}

#[test]
fn stdin_template_resolves_local_assets() {
    live::stdin_template(env!("CARGO_BIN_EXE_fulgur-dev"));
}
