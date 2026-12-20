// Unsafe code calls into the operating system, which is irsync-platform's
// work. Anywhere else it needs its own allow and a reason.
#![deny(unsafe_code)]

// musl's own allocator maps and unmaps every large block, such as the
// buffer for each batch of received packets. That cost a daemon about a
// tenth of its CPU on a large push (ADR-0024, decision 14).
#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    irsync_cli::main()
}
