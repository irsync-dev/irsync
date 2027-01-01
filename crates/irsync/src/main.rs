// Unsafe code calls into the operating system, which is irsync-platform's
// work. Anywhere else it needs its own allow and a reason.
#![deny(unsafe_code)]

// musl's own allocator hands every large block back to the kernel at once
// and is slow under many threads. jemalloc saves a daemon 2 to 7% of its CPU
// on a first copy and a quarter on a re-sync, for about 25 MiB more at a client's
// peak (ADR-0024, decision 20). Other systems keep theirs.
#[cfg(target_env = "musl")]
#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

fn main() {
    irsync_cli::main()
}
