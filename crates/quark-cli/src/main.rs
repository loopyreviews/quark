//! The `quark` command. Everything lives in the library so tests can reach the parser.

fn main() {
    let code = quark_cli::main_with_args(std::env::args_os().collect());
    std::process::exit(code);
}
