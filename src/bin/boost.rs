fn main() {
    if let Err(error) = ufd_core::power_helper(&std::env::args().skip(1).collect::<Vec<_>>()) {
        eprintln!("{error:#}");
        std::process::exit(1);
    }
}
