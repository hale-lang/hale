//! Replay the allocator independently of any particular application.
#[path = "../src/verbs/check/lean/reservation.rs"]
mod reservation;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = std::env::args_os()
        .skip(1)
        .map(std::path::PathBuf::from)
        .collect::<Vec<_>>();
    let [image, out] = &args[..] else {
        return Err("usage: check_reservation EXECUTABLE FRESH_DIRECTORY".into());
    };
    reservation::check(image, out)
}
