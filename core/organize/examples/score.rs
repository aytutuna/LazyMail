//! Scores a local OpenAI-style server on the sorting test set:
//! `cargo run -p lazymail-organize --features testset --example score -- http://127.0.0.1:11434/v1 MODEL`

use lazymail_ai::{MemoryLog, OpenAiStyle, Policy, PriceTable};
use lazymail_organize::{score, Ai, Config};

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(base), Some(model)) = (args.next(), args.next()) else {
        eprintln!("usage: score <base url of a local server> <model>");
        std::process::exit(2);
    };
    let engine = OpenAiStyle::local("local", &base, &model).expect("a local address");
    let policy = Policy::default();
    let prices = PriceTable::builtin();
    let log = MemoryLog::default();
    let ai = Ai {
        engine: &engine,
        policy: &policy,
        prices: &prices,
        log: &log,
    };
    match score::run(&ai, &Config::default()).await {
        Ok(report) => print!("{}", report.to_text()),
        Err(e) => {
            eprintln!("the run failed: {e}");
            std::process::exit(1);
        }
    }
}
