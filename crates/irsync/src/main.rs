// Unsafe code calls into the operating system, which is irsync-platform's
// work. Anywhere else it needs its own allow and a reason.
#![deny(unsafe_code)]

// jemalloc, or musl's own allocator where jemalloc does not work. Other
// systems keep theirs.
#[cfg(target_env = "musl")]
mod allocator;
#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOCATOR: allocator::Allocator = allocator::Allocator;

fn main() {
    irsync_cli::main()
}
