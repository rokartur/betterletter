//! Prints the servers found for each address given: `cargo run -p betterletter-core --example find -- someone@example.com`.

fn main() {
    for email in std::env::args().skip(1) {
        let start = std::time::Instant::now();
        match betterletter_core::discovery::discover(&email) {
            Ok(found) => {
                println!("{email}: {:?} in {:?}\n  {:?}\n  {:?}\n  {:?} {:?}", found.source, start.elapsed(), found.servers.imap, found.servers.smtp, found.servers.provider, found.servers.sign_in)
            }
            Err(error) => println!("{email}: {error} in {:?}", start.elapsed()),
        }
    }
}
