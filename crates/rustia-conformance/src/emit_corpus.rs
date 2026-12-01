use std::path::Path;
fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let [repo, out, mode, index, count] = args.as_slice() else {
        eprintln!("usage: rustia-emit-corpus REPO OUTPUT MODE INDEX COUNT");
        std::process::exit(2)
    };
    if let Err(error) = rustia_conformance::compiled_corpus::emit(
        Path::new(repo),
        Path::new(out),
        mode,
        index.parse().expect("shard index"),
        count.parse().expect("shard count"),
    ) {
        eprintln!("{error}");
        std::process::exit(1)
    }
}
