//! Check the public allocator and its mutex calls in an ordinary executable.
#[path = "../src/verbs/check/lean/allocator_lock.rs"]
mod allocator_lock;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = std::env::args_os()
        .skip(1)
        .map(std::path::PathBuf::from)
        .collect::<Vec<_>>();
    let [image, out] = &args[..] else {
        return Err("usage: check_allocator_lock EXECUTABLE FRESH_DIRECTORY".into());
    };
    allocator_lock::check(image, out)
}
